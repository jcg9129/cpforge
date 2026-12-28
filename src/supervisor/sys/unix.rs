use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::process::Stdio;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe::Receiver;

pub(in crate::supervisor) type Reader = Receiver;
pub(in crate::supervisor) type Writer = OwnedFd;

pub(in crate::supervisor) fn reset_sigchld() -> io::Result<()> {
    // SAFETY: zero is valid initial storage for sigaction; sigemptyset
    // initializes the signal mask before the action is installed.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = libc::SIG_DFL;
    action.sa_flags = 0;
    // SAFETY: action owns writable mask storage.
    if unsafe { libc::sigemptyset(&mut action.sa_mask) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: action is fully initialized, with SIG_DFL and no SA_NOCLDWAIT.
    if unsafe { libc::sigaction(libc::SIGCHLD, &action, std::ptr::null_mut()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(in crate::supervisor) fn pipe() -> io::Result<(Reader, Writer)> {
    #[cfg(all(
        feature = "storage-test-hooks",
        any(target_os = "linux", target_os = "macos")
    ))]
    crate::supervisor::test_hooks::before_pipe()?;
    #[cfg(target_os = "macos")]
    let _creation = super::macos::creation_lock();
    let mut fds = [-1; 2];
    #[cfg(not(target_os = "macos"))]
    // SAFETY: fds points to two writable integers. On success they are new,
    // uniquely owned descriptors, both atomically marked close-on-exec.
    let result = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    #[cfg(target_os = "macos")]
    // macOS has no pipe2. The spawn backend must serialize pipe+fcntl with process
    // creation to prevent inheritance during the brief pre-CLOEXEC interval.
    // SAFETY: fds points to two writable integers; successful outputs are new.
    let result = unsafe { libc::pipe(fds.as_mut_ptr()) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful pipe creation returned two distinct, owned descriptors.
    // Wrapping both before any fallible step guarantees cleanup on every error.
    let (parent, child) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    #[cfg(target_os = "macos")]
    for fd in [&parent, &child] {
        // SAFETY: fd is live and borrowed; F_SETFD only changes descriptor flags.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: parent is live; F_GETFL reads its file status flags.
    let flags = unsafe { libc::fcntl(parent.as_raw_fd(), libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: parent is live; this preserves its flags and enables non-blocking
    // reads. The distinct child write end remains blocking and close-on-exec.
    if unsafe { libc::fcntl(parent.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok((Receiver::from_owned_fd(parent)?, child))
}

pub(in crate::supervisor) async fn read(reader: &mut Reader, buf: &mut [u8]) -> io::Result<usize> {
    // Tokio handles EAGAIN and spurious readiness; the shared layer retries EINTR.
    reader.read(buf).await
}

pub(in crate::supervisor) fn into_stdio(writer: Writer) -> Stdio {
    writer.into()
}

/// A second child stream sharing the same pipe, atomically close-on-exec.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) fn clone_writer(writer: &Writer) -> io::Result<Writer> {
    writer.try_clone()
}

/// Piped stdin: the child end stays blocking, only the parent writer is async.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) type InputEnd = OwnedFd;

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) fn input_pipe() -> io::Result<(InputEnd, tokio::net::unix::pipe::Sender)>
{
    #[cfg(feature = "storage-test-hooks")]
    crate::supervisor::test_hooks::before_pipe()?;
    let mut fds = [-1; 2];
    #[cfg(target_os = "macos")]
    let _creation = super::macos::creation_lock();
    #[cfg(target_os = "linux")]
    // SAFETY: storage holds two descriptors; successful outputs are uniquely owned.
    let result = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    #[cfg(target_os = "macos")]
    // SAFETY: successful outputs are new descriptors, protected by creation_lock.
    let result = unsafe { libc::pipe(fds.as_mut_ptr()) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe creation just returned these distinct owned descriptors.
    let (input, output) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    #[cfg(target_os = "macos")]
    for fd in [&input, &output] {
        // SAFETY: live descriptors owned here; no child can be created concurrently.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    // SAFETY: output is live; only the parent end becomes nonblocking.
    if unsafe { libc::fcntl(output.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        input,
        tokio::net::unix::pipe::Sender::from_owned_fd(output)?,
    ))
}

/// A persistent case retains a second read end until I's containment is gone.
/// Duplicating it preserves the child's blocking file status flags. Registering
/// this duplicate with Tokio would set O_NONBLOCK on the child's read end too.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) fn retained_input_pipe()
-> io::Result<(InputEnd, InputEnd, tokio::net::unix::pipe::Sender)> {
    let (input, output) = input_pipe()?;
    let retained = input.try_clone()?;
    Ok((input, retained, output))
}

/// Called only after I's containment has been confirmed gone. The sole parent
/// writer is consumed here. Only now may the shared read end become nonblocking:
/// I is gone, so this cannot change its stdin behavior. Expect EOF and at most
/// `forwarded` bytes; a retained unexpected writer must never block the reactor
/// or turn this bounded drain into an unlimited stream.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) fn drain_retained_input(
    input: InputEnd,
    output: Option<tokio::net::unix::pipe::Sender>,
    forwarded: u64,
) -> io::Result<u64> {
    drop(output);
    // SAFETY: input is a live owned read end; no process in I's containment
    // remains to observe this change to its shared file status flags.
    let flags = unsafe { libc::fcntl(input.as_raw_fd(), libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the live descriptor is owned here; preserve all other flags.
    if unsafe { libc::fcntl(input.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = [0_u8; 64 * 1024];
    let mut bytes = 0_u64;
    // A concurrently forked child can briefly hold an inherited copy of the
    // write end until its exec closes it, so EOF may lag the drop above.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let length = forwarded
            .saturating_sub(bytes)
            .saturating_add(1)
            .min(buffer.len() as u64) as usize;
        // SAFETY: input is a live, nonblocking owned read end; buffer is
        // writable for length bytes. The parent writer was just closed.
        let count = unsafe { libc::read(input.as_raw_fd(), buffer.as_mut_ptr().cast(), length) };
        if count == 0 {
            return Ok(bytes);
        }
        if count < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if error.kind() == io::ErrorKind::WouldBlock {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                if left.is_zero() {
                    return Err(error);
                }
                let mut ready = libc::pollfd {
                    fd: input.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                let timeout = left.as_millis().clamp(1, 100) as libc::c_int;
                // SAFETY: one valid pollfd for a live owned descriptor.
                if unsafe { libc::poll(&mut ready, 1, timeout) } == -1 {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
                continue;
            }
            return Err(error);
        }
        bytes = bytes
            .checked_add(count as u64)
            .ok_or_else(|| io::Error::other("persistent unread byte count overflow"))?;
        if bytes > forwarded {
            return Err(io::Error::other(
                "persistent unread pipe exceeds forwarded bytes",
            ));
        }
    }
}

/// Both dialogue ends belong to children; neither end is nonblocking.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) fn direct_pipe() -> io::Result<(InputEnd, Writer)> {
    #[cfg(feature = "storage-test-hooks")]
    crate::supervisor::test_hooks::before_pipe()?;
    #[cfg(target_os = "macos")]
    let _creation = super::macos::creation_lock();
    let mut fds = [-1; 2];
    #[cfg(target_os = "linux")]
    // SAFETY: writable storage for two new, uniquely owned CLOEXEC descriptors.
    let result = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    #[cfg(target_os = "macos")]
    // SAFETY: writable storage; creation_lock prevents inheritance before CLOEXEC.
    let result = unsafe { libc::pipe(fds.as_mut_ptr()) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful pipe creation returned two distinct owned descriptors.
    let (input, output) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    #[cfg(target_os = "macos")]
    for fd in [&input, &output] {
        // SAFETY: each descriptor is live and spawn is serialized until marked.
        if unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((input, output))
}

#[cfg(all(target_os = "linux", debug_assertions))]
pub(in crate::supervisor) fn resize_pipe(
    pipe: &tokio::net::unix::pipe::Sender,
    bytes: usize,
) -> io::Result<()> {
    // SAFETY: borrowed live pipe; F_SETPIPE_SZ only adjusts its buffer capacity.
    if unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETPIPE_SZ, bytes as libc::c_int) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Raw console output bypasses Rust's stream locks/buffering: a blocked console
/// forwarder must not hold the lock needed by the final diagnostic writer.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(in crate::supervisor) fn console_write(
    stream: crate::supervisor::Stream,
    bytes: &[u8],
) -> io::Result<usize> {
    let fd = match stream {
        crate::supervisor::Stream::Stdout => 1,
        crate::supervisor::Stream::Stderr => 2,
    };
    if fd == 1 && crate::process::stdout_closed() {
        return Err(io::Error::from_raw_os_error(libc::EBADF));
    }
    // SAFETY: borrows an initialized standard descriptor and a valid byte slice.
    // SIGPIPE is ignored at startup; EPIPE is returned to the forwarding worker.
    let result = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result as usize)
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn direct_pipe_keeps_both_child_ends_blocking_and_cloexec() {
        let (input, output) = direct_pipe().unwrap();
        for fd in [&input, &output] {
            // SAFETY: the descriptors are live and owned throughout the checks.
            let descriptor_flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
            // SAFETY: F_GETFL only reads the live descriptor's file status flags.
            let status_flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
            assert_ne!(descriptor_flags, -1);
            assert_ne!(status_flags, -1);
            assert_ne!(descriptor_flags & libc::FD_CLOEXEC, 0);
            assert_eq!(status_flags & libc::O_NONBLOCK, 0);
        }
    }

    #[test]
    fn retained_input_keeps_the_child_blocking_and_counts_unread_bytes() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (input, retained, output) = retained_input_pipe().unwrap();
                for fd in [&input, &retained] {
                    // SAFETY: both descriptors remain owned during the checks.
                    let descriptor_flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFD) };
                    // SAFETY: F_GETFL only reads live descriptor status flags.
                    let status_flags = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_GETFL) };
                    assert_ne!(descriptor_flags, -1);
                    assert_ne!(status_flags, -1);
                    assert_ne!(descriptor_flags & libc::FD_CLOEXEC, 0);
                    assert_eq!(status_flags & libc::O_NONBLOCK, 0);
                }
                output.writable().await.unwrap();
                assert_eq!(output.try_write(b"unread").unwrap(), 6);
                drop(input);
                assert_eq!(drain_retained_input(retained, Some(output), 6).unwrap(), 6);
            });
    }

    #[test]
    fn retained_input_drain_refuses_a_lingering_writer_without_blocking() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (input, retained, output) = retained_input_pipe().unwrap();
                // SAFETY: output is live; fcntl returns a new CLOEXEC descriptor.
                let duplicate =
                    unsafe { libc::fcntl(output.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
                assert!(duplicate >= 0);
                // SAFETY: the successful duplication is a new uniquely owned fd.
                let _lingering = unsafe { OwnedFd::from_raw_fd(duplicate) };
                drop(input);
                let error = drain_retained_input(retained, Some(output), 0).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
            });
    }
}
