# macOS supervisor

Ordinary roots use the Unix lifecycle core on Linux and macOS. Darwin native
operations live in `src/supervisor/sys/macos.rs`; `root_macos.rs` supplies the
observer integration. Linux's mechanisms and lifecycle ordering are unchanged.
No new dependency or Tokio feature is required.

## Creation and inheritance

Creation uses `std::process::Command::spawn` and `process_group(0)`, with an
absolute executable, explicit cwd, cleared/replaced environment, and prepared
standard streams. Only the supervisor consumes the returned child's status.
The temporary `Child` is decomposed and forgotten, as on Linux.

The signal policy matches Linux: inherit the creator's signal mask and ignored
dispositions, except for Rust's normal SIGPIPE reset to default. Startup restores
SIGCHLD to default and clears SA_NOCLDWAIT. An empty child signal mask or a reset
of every ignored signal is **not** promised. The source audit covered
[Rust 1.85's Unix Command implementation](https://github.com/rust-lang/rust/blob/1.85.0/library/std/src/sys/pal/unix/process/process_unix.rs)
and the [stable implementation](https://github.com/rust-lang/rust/blob/stable/library/std/src/sys/process/unix/unix.rs):
the eligible posix_spawn path sets the process group in spawn attributes, resets
SIGPIPE through spawn attributes, and inherits the mask; the fork/exec fallback
sets the process group and SIGPIPE before exec and also inherits the mask.
Re-audit these implementation details when changing toolchains. Unstable
`-Zon-broken-pipe` overrides are outside this build policy.

There is no application `pre_exec` callback on Darwin. Thus application code
never allocates, logs, enumerates descriptors, accesses the environment or takes
a lock after fork. Any future callback must prepare its inputs beforehand and
use only async-signal-safe calls and allocation-free error handling. It must
preserve Rust's private spawn-error channel.

At startup, before workers, `/dev/fd` enumeration marks inherited descriptors
above 2 CLOEXEC, excluding the directory stream's own descriptor. It never
closes them. Rust file opens use O_CLOEXEC, and stdio stays CLOEXEC until std's
duplication onto 0–2. Darwin lacks pipe2 and kqueue1: a common creation mutex
serializes pipe/kqueue creation plus F_SETFD with every supervisor spawn. The
mutex is acquired only in the parent. Startup sanitization alone would not
cover these concurrent creation windows.

## Observation, reaping and cleanup

Each run owns a CLOEXEC kqueue registered with Tokio AsyncFd. Registration uses
one EVFILT_PROC/NOTE_EXIT change, EV_ADD | EV_RECEIPT, one receipt slot, and a
zero timeout. Count, pid, filter and EV_ERROR are validated before inspecting
receipt data. Zero acknowledges registration; ESRCH latches exit; other errors
record Register and select bounded polling. EINTR retries both call failures
and error receipts. These receipt semantics follow the
[Apple kqueue manual](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/kqueue.2.html).

Successful registration is followed by waitid(P_PID, WEXITED | WNOHANG |
WNOWAIT). Every waitid attempt starts with a fresh zeroed siginfo_t, including
EINTR retries. Queue exit events require the matching pid, EVFILT_PROC and
NOTE_EXIT; EV_ERROR is handled separately. A consumed exit event remains
latched, including across cancellation of an observer future. Reactor/queue
failures during the async wait record Register and switch to polling with the
same 1–10 ms backoff as Linux. A synchronous exit check whose queue read fails
takes one non-consuming polling step instead, so a queue failure never abandons
the still-owned root. A real-kernel test explicitly awaits the queue fd
through Tokio, beginning while the root is live, and verifies the latch after
clearing readiness.

The shared core performs group termination under its signalling capability,
then verifies the group while keeping the root unreaped. It revokes signalling
before wait4(WNOHANG). Zero is a pending reap and retries with backoff until the
existing two-second deadline. Timeout transfers the still-owned root; the
cleanup service continues polling. No path restores numeric signalling
authority after a consuming-wait attempt. killpg accepts ESRCH and EPERM (the
latter also occurs for a zombie-only group); verification independently decides
whether live members remain. Connected sessions share the same Unix root
coordination: root-only kills preserve descendant writers until the final
transport drain, then group kill, libproc verification and consuming wait follow
the ordinary lifecycle. Kqueue exit latches and zero-return wait4 retries apply
to both session roots.

### Group verification

`sys/macos_proc.rs` implements execution contract §4.4. Each root reserves a
64 Ki pid buffer before it can be transferred, including a drop before exit
observation. Enumeration initially supplies room for 512 pids to
`proc_listpids(PROC_PGRP_ONLY, pgid, ...)`. A full result doubles that window
with checked arithmetic; a full 64 Ki pid result is Truncated. The allocated
buffer never grows during scanning or transfer. Negative, oversized or
unaligned byte counts are Malformed. Enumeration errors are Io; ENOSYS and
ENOTSUP from either API mean Unsupported.

Both libproc wrappers clear errno immediately before the call and capture it
immediately afterward: zero alone cannot distinguish an empty list from an
error. Inspection requires exactly sizeof(proc_bsdinfo) and zero errno before
reading any fields. ESRCH skips a vanished pid; other errors and short or
oversized info results are InfoFailed. Each nonzero, non-root pid is checked
again for current pbi_pgid membership and pbi_status != SZOMB liveness. Negative
pids are Malformed. Successful empty enumeration can confirm, including a group
with only an unreaped root or zombie descendants.

The pidinfo argument is **1**: XNU's
[PROC_PIDTBSDINFO lookup](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/proc_info.c)
uses a nonzero argument to include zombies. A real-kernel fixture keeps an exited
child unreaped under a living parent and requires its full SZOMB record. The
[libproc wrappers](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.c)
and [SDK definitions](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/proc_info.h)
define these return conventions and group selector. All functions and structs
come from pinned libc 0.2.191. Only PROC_PGRP_ONLY is supplied locally as the SDK
constant 2, because that libc release omits it; no additional FFI is needed.

Polls perform at most one enumeration and 64 entry steps, yielding after about
1 ms between native calls. The kernel calls themselves cannot be preempted;
deadlines are checked before and immediately after them, throughout inspection,
and before accepting completion. Full-buffer retries yield between calls.
Completed scans with survivors repeat with 1, 2, 4, 8, 10 ms backoff. Entry delay
injection schedules a future poll instead of sleeping. Scan progress, delay,
backoff and buffers move with the root, so no transferred run sleeps on the
cleanup service or loops there until its deadline.

The contract does not prescribe malformed-count classification, a pidinfo
argument, or how to report a newer interrupted scan after an earlier live scan.
The choices are Malformed, arg=1, and Incomplete respectively. At the cleanup
deadline the most recent completed scan that found live members supplies
Incomplete's survivor count, whether the deadline falls in backoff or inside a
newer unfinished scan: a rescan cut short has not observed those members gone,
and reporting Unverified instead would let them pass. Without any completed
scan the result is ScanIncomplete. An earlier reap deadline takes precedence (including equal
deadlines) and returns ReapDeadline with the unfinished scan retained for the
service. No partial scan can confirm. These are group observations, not proof
against descendants escaping with setsid or setpgid.

The capability report includes a compiled libproc cleanup entry with a
non-spawning probe of the caller's group enumeration (which must list the
caller) and BSD info. Every run
still checks all syscall results independently.

## Accounting, limits and validation scope

wait4 ru_maxrss is converted directly to bytes on Darwin, without Linux's
multiplication by 1024. CPU uses ru_utime plus ru_stime. Both measurements retain
the shared RootAndWaitedDescendants scope, MaxOfProcesses/Sum aggregation and
method strings. Signed values are clamped at zero. Measurements become Final
only when cleanup is Confirmed under execution contract §7.1; otherwise they
remain Partial. Unverified does not block a pass.

`PeakMemory` uses the root's `proc_pid_rusage(RUSAGE_INFO_V4)` lifetime maximum
physical footprint after non-consuming exit observation and before `wait4`.
Both surrounding `PROC_PIDTBSDINFO` reads must identify the same pid, start time
and run group. A successful read is final for root scope even when descendant
cleanup is unverified. If it fails, the sampled root maximum is partial with
reason `sampled`; no validated root sample means null with `accounting_failed`.
The hosted-Darwin test reads an unreaped fixture after touching 64 MiB and
compares it against a baseline from the same test. The probe does not establish
that zombie reads work on a release or architecture.

Accounting or `SampledMemory` reserves a parked sampler and its worker credit
with all other workers before creation. Activation immediately after spawn
starts the first sample; subsequent monotonic deadlines target 10 ms and skip
delayed ticks. Group enumeration interprets libproc's result as bytes, grows a
bounded buffer and rejects saturation. Distinct processes get identity checks
around each current footprint read. Only complete, non-overflowing sums strictly
above the page-rounded threshold can request a stop. Root samples remain useful
when another member makes a sample incomplete. Spikes between samples can be
missed; overshoot is unbounded, shared pages can be counted more than once, and
group escape escapes enforcement.

Stops and exit observation stop new samples. The observer never joins a worker
inside a native call: it polls completion at the existing reap deadline and
transfers a delayed worker with its credit, buffers and root ownership. The
cleanup service retains the unreaped root until the sample boundary. Logical
records copy aggregate counters and never share mutable sampler state.
Sessions record `OwnLimit(Memory)` through canonical coordinator ordering before
killing the group; a decisive memory fact precedes peer teardown. Stress roles
use the same per-run sampler and retirement path.

`SampledMemory` is installed as `sampled_phys_footprint`; address-space, cgroup
and job-commit limits remain unsupported on Darwin. Phase 3 checks capability
and checked page rounding against `u64::MAX`. Doctor reads an actual temporary
live child, also checking group enumeration for the sampled-limit line. It
always reaps that probe and explicitly does not claim zombie-read validity.
libc 0.2.191 supplies the V4 layout, constants and functions; no extra FFI or
dependency is required.

The five existing lifecycle/execution/build/job suites also run on macOS. Tests
use libproc to observe fixture identities, including zombies (pidinfo arg=1).
Linux pidfd, procfs inspection, thread enumeration, slow-scan injections and
local-limit assertions stay Linux-only. Ordinary group termination, deadlines,
cancellation/drop, transfer, capture, resource counters, RSS tolerance and CPU
assertions are shared. Darwin also checks cwd and the complete environment by
executing pwd/env; file-stdin assertions run on both platforms. Scheduling allowances scale on macOS; policy deadlines
do not. Real C++/Python/Java build/run tests are enabled, with test configuration
selecting Homebrew g++-14 on macOS.

Darwin-specific tests cover ESRCH registration after exit, receipt validation,
registration-error fallback, forced polling, Tokio queue readiness, fresh
no-event probes, finite zero-return reap retries, CLOEXEC startup, Send transfer
types, capabilities, unsupported limits and connected-root zero-return reap
retries.
Cleanup tests exercise a root without descendants, group-killed live members,
a deliberately skipped per-run kill yielding Incomplete{1}, unreaped zombie
members, membership rechecks, ESRCH, malformed sizes, injected list errors,
short pidinfo, full-buffer retries through the cap, deadline precedence,
allocation retention, and progress on another transferred run during a delayed
scan. Kill suppression lives only in the test root's lease; syscall faults live
only in the affected test scanner, with no process-global switch. Fixtures that
outlive a skipped kill self-release through file gates, including on panic.
Direct/relay sessions, transcripts, the idle watchdog, shared deadlines and
cancellation run on Linux and macOS. Direct pipes use pipe plus FD_CLOEXEC under
the creation mutex on Darwin, preserving blocking child ends. Relay endpoints
and transcript files share the Unix implementation. Windows sessions still
return Unsupported before admission or endpoint setup. The capability report
and doctor advertise connected support on the two supported Unix platforms.

The session acceptance suite runs on both platforms, including stalled and
independent directions, EOF, peer completion, cancellation/drop, rollback,
transcript gaps/failures, idleness and repeated leak checks. Darwin counts fds
through /dev/fd and threads through PROC_PIDTASKINFO; descendant identity and
zombie checks use PROC_PIDTBSDINFO with arg=1. Readiness files and coordinator
exit notifications replace timing guesses for exit ordering and cancellation.
The exact 4096-byte partial-forward case uses a debug-only forwarding barrier on
both platforms because Darwin has no F_SETPIPE_SZ. Byte counts, queue bounds, timing assertions and
policy deadlines are unchanged; no macOS session tolerance is added. The tiny
exchange latency benchmark remains Linux-only.

The compatibility target remains macOS 13+. Validation covers the macOS
releases and architectures exercised in CI (currently arm64 macOS 26); older
releases and Intel are not separately validated. Real-kernel cleanup tests must
pass on each release claimed as validated; the capability probe alone does not
establish release coverage. The child signal state is the same as on Linux, as
described under Creation and inheritance.
