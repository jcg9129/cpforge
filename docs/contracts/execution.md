# Execution contract

The combined cache, file-set, shrinking, transcript-playback and two-pass
amendment specifies release behavior; its fixture rows are requirements,
not a claim of implementation.

Status: v5. Normative for the `supervisor`, `jobs` and `report` modules.
Storage (run directories, leases, pruning, retention accounting) is defined
in `storage.md`; configuration (how a spec is produced, placeholders, shell
mode, hooks, `repeat`, runs per job) is defined in `config.md`; result
derivation, the report format, exit statuses and machine output are
defined in `report.md` (the report contract).

It includes the judging additions (judge roles and their profiles §2.1,
stages `Checker`, `Validator`, `Interactor` §2, the reservations of judging
runs §5.4, the test precedence §6.4, the resolution of the connected-run
items §9a), the stress additions (iterations and iteration runs §1, stages
`Generator` and `Brute` §2, the one-live-iteration rule §3.3, byte release
after confirmed removal §5.4, the retirement deadline §5.5, per-iteration
persistence settlement §6.2, iteration events §9; the lifecycle itself is
`stress.md` §6, the stress contract), the submission additions (stages
`Submit` and `SubmitProbe` §2 and their defaults §5.5 for the `submit` job
of the submission contract, `submit.md` §6; the helper operation
`ClipboardHelper` §2 with the sink `Null`, the cleanup result `Released`
and its root-exit rule §4.1 step 6, submission contract §9.3), the doctor
helper `DoctorProbe` (§2, bounded memory capture and normal containment), and the
file-I/O additions (staging of the input file into a solution run's
`cwd/`, the stdin of such a run, collection of the output file under the
capture caps, its reservations and scratch removal §5.6, and the checker's
`output` for such a problem §2.1; the declaration is configuration
contract §6.2 `io`, the verdicts and report members report contract
§2.15). References labelled *checkers design* point to
`../design-checkers.md`.

**Helper operations** (the one normative statement
of helper lifecycles; the submission contract §9.3 refers here for
`ClipboardHelper`). `BrowserHelper` opens UI links. A helper run is an
ordinary supervised run outside any job plan. The `ClipboardHelper` and
`BrowserHelper` lifecycle is:

1. *Host.* The caller (the source-copy command, or a `submit` job at
   phase A, or the UI browser effect worker) opens a **helper host**: it reserves
   atomically, without blocking, 1 thread credit (§3.3) and creates one creation
   thread, before any child exists. Failure: credit returned, outcome
   `NotStarted{Worker}` or `NotStarted{CleanupCapacity}` (no process). A `submit` job's own
   creation thread is not used (its queue may already be closed).
2. *Admission.* The run reserves one cleanup slot with its transfer-queue
   entry (§3.3); it needs no other worker: stdin is `File` for clipboard,
   `Null` for browser; stdout and stderr use `Sink::Null` (the child's stream
   opened on the null device by the creation thread; no pipe, reader or drain),
   which is legal only for these helper kinds. Reservation failure → `NotStarted{CleanupCapacity}`.
3. *Creation* on the host's creation thread exactly as §3.4 (open stdin and
   null devices, commit, spawn with its own process group, register);
   `NotStarted` reasons as for any run. Nothing is persisted: no spec,
   record or `cleanup.log`; the result exists only in memory.
4. *Observation.* §4.1 step 4 (pidfd or polling) and §4.2 (kqueue); an
   observer failure takes the polling fallback; `Unknown` status is
   reported as the helper's failure.
5. *Exit without a stop trigger* (the root exited before any deadline,
   cancellation or kill request was committed): the **handoff**. Instead
   of §4.1 step 6's containment kill and cleanup scan, the supervisor
   clears the signalling capability, reaps the root (§3.1.6 order, reap
   deadline as usual) and records cleanup `Released`: members still in
   the group (a selection server or browser) are no longer cpf's, and the group
   is never signalled again.
6. *Stop trigger* (wall deadline 2 s for clipboard, 10 s for browser;
   cancellation): §4.1 step 7 and then step 6 **unchanged**: `killpg`, reap,
   cleanup verification (`Confirmed`, `Incomplete` or `Unverified`).
   `Released` never follows a trigger.
7. *Transfer and teardown.* A root not reaped by the reap deadline is
   transferred with its slot to the cleanup service (§3.3) like any run.
   The host then closes its creation queue, which hands the thread and its
   credit to the cleanup poller (§3.3). Orderly exit and force exit treat
   the helper like any run (§3.4, §8.2).

`BrowserHelper` resolves `open` (macOS) or `xdg-open` (Linux) on the captured
PATH and passes the HTTP(S) URL as one argv element, without a shell. All three
streams use the null device. Unsupported platforms start no process. The UI
runs this operation as a worker effect and reports success or failure inline.

The separate **`DoctorProbe`** helper runs each of `cpf doctor`'s effective
C++ debug build and run stages. It does not use the clipboard handoff.

1. *Host and admission.* Each stage opens its own helper host with
   `Creator::start`, then reserves one cleanup slot and its transfer entry
   with `admit`, then calls `create_root` on that host. Host reservation or
   thread creation failure is `NotStarted{Worker}`; run reservation failure
   is `NotStarted{CleanupCapacity}`. Setup failures use §3.4's `NotStarted`
   reasons. All reservations precede child creation.
2. *I/O.* Stdin is `Null`. Stdout and stderr share one pipe and one bounded
   `Sink::Memory` capture (recorded in the in-memory stdout capture), with
   a fixed **64 KiB combined budget**, `Exceed::Kill`, and no events. The
   creation thread opens the pipe and duplicates its child writer CLOEXEC
   before spawn; setup failure is `NotStarted{Setup}`. The async reader
   follows §5's observation, drain and transfer rules. It needs no credited
   worker thread; there is no sink worker, file or uncredited pipe-reader
   thread. Stored diagnostics stay bounded at 64 KiB, and the doctor line
   shows at most the first **4 KiB** of a failed stage's combined output,
   including when a deadline or output cap stops the stage.
3. *Inputs and deadline.* Program, arguments, complete environment and cwd
   come directly from the resolved effective stage. No local limits or
   measurements are requested. The caller starts one **10 s shared budget**
   before preparing the build stage. Immediately before each helper call,
   it passes the remaining duration as `RunControls.wall_deadline`; an
   exhausted budget refuses the next stage. A wall stop fails the probe
   with `10 s probe deadline reached`. As in §3.4, setup duration is outside
   the supervisor wall-deadline guarantee. A failed stage prevents the
   next stage from starting.
4. *Containment and observation.* Normal root observation and containment
   apply on Linux and macOS: root exit follows §4.1 step 6; a stop trigger
   follows step 7 then step 6. Kill, reap and cleanup verification are
   unchanged, and cleanup is never `Released`. Linux uses the process-group
   path, without a run cgroup or memory sampler: helpers have no persisted
   job, lease or cgroup ownership marker (§4.1). This exemption applies to
   the doctor as well as the clipboard; it does not exempt containment
   cleanup. If the helper is the first spawn, select the process-wide
   non-cgroup fallback before spawning, as for the clipboard. Platforms
   without supervisor root creation (currently Windows) return
   `NotStarted{Unsupported}`; they must not launch an unsupervised probe.
5. *Teardown and persistence.* `wait_root` receives `RunControls`, then the
   creator is dropped, closing its queue and transferring its thread and
   credit to the cleanup poller. Transfer, resource release and exit follow
   §§3.3–3.4 as for any run. Nothing is persisted: no spec, record, capture
   file or `cleanup.log`. The caller's existing `.cpf-doctor-debug-<id>`
   scratch directory under the workspace (or invocation cwd), including the
   source and binary, is removed by its `Scratch` drop. Only the diagnostic
   line leaves the operation.

MUST / MUST NOT / never are requirements. Defaults are overridable by
configuration (see `config.md`) unless marked *fixed*. Where a guarantee is
narrower than
one might expect, the narrowing is stated in place; this contract prefers an
honest weak guarantee to an unproven strong one.

## 1. Terms and guarantee levels

- **Run:** one supervised process tree started from one
  `ResolvedExecutionSpec` (a build, one test execution, one `repeat`
  iteration, one custom command or hook invocation).
- **Job:** a cancellable unit made of runs (`cpf test` = build + one run per
  test + comparisons). Jobs own cancellation and produce the final report.
- **Iteration:** the admission unit of a stress job
  (stress contract §1): one generated input and its ≤ 5 (batch) or ≤ 8
  (interactive) **iteration runs**, each an ordinary run of this contract
  identified by `<iteration>.<role>` instead of a report run id. Cumulative
  counts of iterations and runs are unbounded `u64`s; what a job holds at
  once is bounded by one live iteration (§3.3, stress contract §6.6).
- **Root:** the process `cpf` creates. **Containment unit:** Unix process
  group (plus a delegated run cgroup on Linux when usable), Windows Job Object. **Tree:** the live members of the unit.
- **Supervisor:** the per-run state machine. **Cleanup service:** one
  process-wide component owning resources that outlive their supervisor
  (§3.3).

Facts kept separate, never merged: **termination requested**, **root
exited**, **cleanup result**, and four milestones:

1. **capture frozen:** stream outcomes (bytes stored, completeness, losses)
   are fixed; later writes, if any, are not counted and the file is not used;
2. **record finalized:** the `RunRecord` exists in memory and never changes;
3. **record persisted:** written to the run directory (or a `PersistError`);
4. **resources released:** every pipe, handle, thread, reservation and
   process identity of the run is gone.

Unix process-group escape (`setsid`, daemonising) outside cgroup runs and
processes reaped by someone else are documented limitations; this is not a sandbox.

## 2. Input type

```rust
pub struct ResolvedExecutionSpec {
    pub stage: Stage,                    // Build | Run | Command | Hook | Checker | Validator
                                         // | Interactor | Bridge (judging, §§2.1, 2.3) | Generator | Brute
                                         // (stress contract §3.1)
                                         // | Submit | SubmitProbe | ClipboardHelper | BrowserHelper | DoctorProbe
    pub program: PathBuf,                // resolved executable; shell mode already turned into program+args (configuration contract)
    pub args: Vec<OsString>,
    pub cwd: PathBuf,                    // absolute (storage contract decides which directory)
    pub env: EnvSpec,                    // complete final environment (configuration contract)
    pub stdin: StdinSource,              // Null | File(PathBuf) | Forward (raw mode, §8.1)
                                         // | Connected(PeerRef) (reserved, §9a)
    pub stdout: StreamPolicy,
    pub stderr: StreamPolicy,
    pub wall_deadline: Duration,         // always present, > 0
    pub deadline_group: Option<GroupRef>,// sessions only (§9a); otherwise always None
    pub limits: Vec<LocalLimit>,         // validated and normalised before spawn (§7.2)
    pub measure: Vec<MetricKind>,
    pub stage_input: Option<StagedInput>,   // §5.6; None outside file-based I/O
    pub output_file: Option<OutputFileSpec>,// §5.6
}

pub struct StreamPolicy {
    pub sink: Sink,                      // File(PathBuf) | Forward(ConsoleStream) | Discard
                                         // | Null (ClipboardHelper and BrowserHelper only)
                                         // | Memory (DoctorProbe: bounded combined capture)
                                         // | Connected(PeerRef) (reserved, §9a)
    pub budget: u64,                     // output budget on observed bytes, independent of sink
    pub on_exceed: Exceed,               // Kill | Discard
    pub events: bool,                    // emit OutputChunk events (TUI, tests); default false
}
```

On Unix, cpf sets `PWD` to the child's working directory unless the stage's
`env`/`env_remove` names it.

The spec is immutable. The supervisor never reads configuration or workspace
files. Declared artifacts (design §5.2) are validated by build orchestration
(build planning), not by the supervisor. Every run persists its resolved spec as a
versioned record (location: storage contract), except helper operations
above, which persist nothing; `spec_digest` is SHA-256 over a canonical
encoding: Unix `OsString` as raw bytes, Windows as WTF-16 code units,
length-prefixed, fields in declaration order. `spec.json` encodes native
values as report contract §3.3 `ns`; `spec_digest` is unaffected (it is
computed over this binary encoding). Each run's `spec.json` also records
`os` and `arch` next to `platform`, using `std::env::consts::OS` and `ARCH`.
Spec metadata schema 2 (C45) also records `configuration_origins`, a stable,
deduplicated array of `{ file: ns, key: string, line: u32?, col: u32? }` for
effective command, cwd, environment, deadline, caps and limit settings.
The key is the original supplying configuration path, including a site,
profile or platform branch. Positions are 1-based; generated defaults and
CLI settings may have null positions. Source spans and values are omitted.
These origins are inspection evidence and do not enter the binary execution
digest, status fingerprints or build-cache keys. Writers emit spec schema 2;
readers accept legacy schema 1 without this member and schema 2 with it.
Future spec versions remain protected from pruning. Run records remain
schema 1 and the job-report envelope remains schema 2; reports reference the
spec through their existing execution artifact reference.

These identify the host of the selected solution run for preserved transcript
playback (C §9.6), including portable programs. The binary digest appends
these two strings, in `os`, `arch` order, after all execution fields, each
as length-prefixed UTF-8. Legacy specs with neither member use the original
binary encoding without this suffix. Binary framing uses little-endian
`u64` integers and vector counts, byte-length-prefixed native strings and
enum tokens, and one byte (`0` or `1`) for booleans. Windows native strings
contain little-endian WTF-16 code units; their length prefix counts bytes.
Enum tags use the schema's lowercase tokens; durations use microseconds,
and an absent deadline group uses the token `none`. If `spec.json` has
already been written with another native encoding, this is a `spec.json`
schema increment. The serialised spec has a size
limit (configuration contract: 256 KiB) checked before the run is admitted.
`Connected` variants and a `deadline_group` exist only inside a session
pair (§2.1, §9a); a plain run that requests them is rejected at validation
(`NotStarted{Unsupported}`).

### 2.1 Judge roles and profiles

Judge roles (checkers design §1) are the **checker**, the **validator**
the **interactor** and the **bridge** (§2.3). Each run of a role is an ordinary
`ResolvedExecutionSpec` with stage `Checker`, `Validator` or `Interactor`,
produced by configuration contract §9.1.2 from the role spec and the
role's captured files; role builds are ordinary `Build` runs with their
own output roots. The interactor run and the solution run of one test form
one **session** (checkers design §5, the supervisor's `SessionSpec`): its
two runs are admitted atomically, and their `Connected` endpoints and the
session deadline exist only there. Nothing about a role comes from fetched
data.

**Private directory.** Every judge run's `cwd` is its own fresh `cwd/`
(storage contract §7), its **private directory**. During the run's
preparation (after its admission, before process creation, §3.4), the job
stages into it the files of the table below, each by
reflink or byte copy (regular files only, exclusive creation) with its
exact size reserved first (§5.4), and passes their **absolute** paths. The
names are *fixed*: `input`, `output`, `answer`, `tout`, `report`; the
declared assets of the role are staged beside them (below). A staging
failure makes that run `NotStarted{Setup}` (infrastructure). This is
wiring, not isolation: a judge can read other paths.

| Role, profile | Arguments appended (configuration contract §9.1.2) | stdin | Staged before the run |
|---|---|---|---|
| checker, `testlib` | `<input> <output> <answer> <report> -appes` | null | `input`, `output`, `answer`; `report` is a path that does not exist |
| checker, `simple` | `<input> <output> <answer>` | null | `input`, `output`, `answer` |
| interactor, `testlib` | `<input> <tout> <answer> <report> -appes` | connected to the solution's stdout | `input`, `answer`, `tout` (created empty); `report` does not exist |
| validator, `testlib` | none | `input` | `input` |
| validator, `simple` | `<input>` | `input` | `input` |

- `input` is a copy of the test's frozen input; `answer` a copy of its
  frozen answer, or an empty file for a test whose answer is deliberately
  none under `answer = "none"` (configuration contract §9.1.4). `output`
  is, for a batch checker, a copy of the solution run's stdout capture file
  (`<run>/out/stdout`, as frozen), and, for the follow-up checker of a
  session, a copy of the interactor's `tout` read as below. A batch problem
  with file-based I/O (configuration contract §6.2 `io`) stages the
  solution's collected output file instead: with
  `io.output` the checker's `output` is a copy of `<run>/out/output`, the
  solution run's extracted output file (§5.6), never its stdout; with
  `io.input` alone it is the stdout capture as above. A checker is
  admitted only when that file was collected (report contract §2.15);
  `input` is the frozen input in every case. Validators are unaffected by
  `io`. Interactive problems refuse file-based I/O for the solution
  (checkers design §9).
- **Declared assets** (checkers design §2.4): the role spec's `assets`
  (configuration contract §9.1.2) are staged into the private directory at
  their problem-relative paths (directories created as needed), with the
  same copy, reservation and removal rules as the fixed files, before the
  fixed files; the configuration refuses an asset whose first path
  component equals a fixed name or `transcript`, so no collision is
  possible.
- A checker's or validator's stdout and stderr, and the interactor's
  stderr, are captured to files under the stage's caps (§5.5 run defaults
  unless the role spec sets them). A checker's or validator's stdout is
  never consumed, so only a `Kill` breach of it matters (an own limit);
  the interactor's stdout is the dialogue (checkers design §5.5).
- With a seed declared (configuration contract §9.1.6) the seed is in the
  environment or is the last argument, as declared.

**Reading judge artefacts.** After the judge's capture is frozen and its
cleanup has a result, apply execution stage 1 below before opening or
extracting anything. In sessions, a stopped judge or a natural
`RootExited{memory_limit: true}` is `NotRead` under checkers design §6.1
rule 5.1, even with exit 0 and confirmed cleanup. Its own memory stop or
natural memory exit is decisive before follow-up checker admission; a
teardown stop keeps its existing nondecisive meaning. For a judge eligible
to be read:

- `report` is opened without following links, its type is checked on the
  opened handle, and it is read with a bounded read of at most 64 KiB + 1
  byte (checkers design §5.5). A missing file, a link, a non-regular file,
  a permission error or more than 64 KiB are `ReportInvalid` (the judge's
  own file in its own directory); any other read error is a check error
  (infrastructure, report contract §2.11).
- `tout` is read only when the interactor's cleanup is `Confirmed`, by the
  same opening rules, bounded at 64 MiB + 1 byte: missing, a link,
  non-regular, not readable (permission) or larger than 64 MiB is
  `ArtefactInvalid` (`tout_missing`, `tout_not_regular`, `tout_unreadable`,
  `tout_too_large`) attributed to the interactor (checkers design §6.4). It is read in every checking mode
  (checkers design §6.1 rule 5.4), independently of any checker.
- **Extraction.** The report and `tout` are **extracted** into retained
  job storage outside `cwd/`, as `<run>/judge/report` and
  `<interactor run>/judge/tout` (tool-created files; each reserves its exact
  size first, E §5.4; published by exclusive creation). Extraction is part
  of reading the judge, before the judge's `ValidationDone` (sessions) or
  check (batch) and before any checker decision, so it never depends on a
  checker's admission. Two outcomes are distinct:
  - **Rejected before extraction**: a missing file, a link, a non-regular
    file, a permission error, or more than the bound (64 KiB for the
    report, 64 MiB for `tout`) is the judge's failure, decided from the
    open and the bounded read: `ReportInvalid` or `ArtefactInvalid` as
    above. Nothing is extracted and the retained path is `null`. Every
    other outcome is decided from the extracted bytes only.
  - **Extraction failure**: a reservation refusal, or an I/O error while
    reading an artefact that passed those checks or while writing its copy
    (including any read error not listed above), is on cpf's side:
    infrastructure, never `ReportInvalid` or `ArtefactInvalid`. In a batch
    test it is a `check_error` in `tests[].check` (report contract §2.11
    B23) and the checker's `judges[].result` is
    `not_read{extraction_failed}`. In a session the judge's
    `ValidationDone` is `NotRead` (reason `extraction_failed`) and the
    condition is an infrastructure condition of checkers design §6.1 item
    8: if the record has no `Infrastructure` fact yet, one (detail kind
    `judge_extraction`) is recorded in the same wakeup; if it already has
    one, that fact's `suppressed` count is incremented instead and no
    second fact is recorded (report contract §10, checkers design §6.1
    rule 5 amendment). The closed record is valid and the reducer decides
    `infrastructure` at step 1; no `AuthorityComplete` is recorded. The
    checker facts follow emission item 1 unchanged: after the interactor's
    extraction failure, a planned follow-up checker that has not started
    gets `CheckerSkipped` by item 6 (`Cancelled` if a `CancelRequested`
    exists, else `NotEligible`); a follow-up checker that already started
    and whose own extraction fails keeps its `Started`, `RootExited`,
    `CleanupResult` and gets its own `ValidationDone{NotRead}`; mode
    `interactor` has no checker fact.
- **Follow-up checker staging.** Only an eligible follow-up checker
  (checkers design §6.1 item 6), once admitted, gets `output` staged from
  `<interactor run>/judge/tout` during its preparation; a skipped checker
  stages nothing, and the extracted `tout` stays as evidence.
- A checker or interactor whose cleanup is `Unverified`, of either
  profile, is not read and gives no `Ok` result (checkers design §6.1 rule
  5.3 and §6.4: no surviving writer may change a file while it is read, and
  in a session the rule applies to every started judge); a crash, a stop
  or an own limit (stage 1) still decides first. In a batch test this is
  `Unchecked{CheckingUnverified}` (report contract §2.11 B22); in a session
  it is `ValidationDone{_, Unverified}`. Validators read nothing but their
  frozen exit status and capture, so for them `Unverified` is a note only.
  Cleanup `Incomplete` is infrastructure as for every run.
- **Order against the cwd measurement.** For a judge run the steps after
  the cleanup result are, in this order: (1) the report and `tout` are read
  and extracted as above; (2) the staged copies and assets are removed
  (judge scratch, below, for this run's own staged files); (3) only then is
  `cwd/` measured and, beyond `cwd_bytes`, cleared with `CwdOverflow`
  on a credited per-run worker, within a single fixed 5 s deadline from
  the start of step 3, with cancellation able to stop waiting. Timeout or
  I/O failure adds `cwd_unmeasured` (reason `timeout` or `io`), cancellation
  adds reason `cancelled`; the step never changes the verdict. A still
  running worker and its credit, lease and retained-byte accounting pass
  to cleanup until it returns (storage contract §6.4). Staged files are
  tool-created and never count
  towards `cwd_bytes`; what remains measured is what the judge wrote,
  including its own `report` and `tout` in `cwd/`, which clearing may
  delete. The retained evidence is the extracted copies in `judge/`, which
  are outside `cwd/` and never cleared by it; a cleared `cwd/` therefore
  never turns a valid report or `tout` into `ReportInvalid` or
  `ArtefactInvalid`. A failed
  removal in step 2 is a `judge_scratch` warning, and the remaining staged
  bytes are excluded from the measurement by their recorded sizes.

**`testlib` profile** (checkers design §2.1). The tested header (commit,
SHA-256, licence and header notices, the outcome list of that header) is
recorded in `docs/testlib-profile.md` and exercised in CI; it is the CI
profile, distinct from any header a user compiles against, and it is never
part of a release archive. **Header provenance is candidate-only.** cpf
does not observe which file the compiler opened and captures no build
trace, so it never claims which header was compiled. It records a
**candidate**: the captured `testlib.h` that a quoted `#include
"testlib.h"` in a captured source would resolve to first (exactly one
captured file of the role named `testlib.h`, in the same directory as
every captured source; C and C++ search the including file's directory
first for quoted includes), with its SHA-256 and whether that equals the
tested header's. A candidate is not proof: a conditional or indirect
include, a forced include (`-include`), an include path, a wrapper compiler
or a source that includes no header can make the build use another header
or none. When no candidate exists the reason is recorded: `none` (no
captured `testlib.h`), `ambiguous` (two or more), `not_beside_sources`,
or `angle_include` (a lexical scan of the captured sources finds a line
`#include <testlib.h>`, possibly with whitespace around `#` and `include`,
which searches include paths, not the source's directory). The report
states the restriction (report contract §4.4); it is never a detected
error. The first failing stage decides; nothing is
inferred from an invalid or partial document:

1. **Execution facts** of the judge run, before anything is read: an own
   limit (wall deadline, a committed sampled memory stop, a `Kill` output
   breach, for the interactor its dialogue cap), a natural Linux exit with
   memory evidence frozen at root observation (§4.1, any status including
   exit 0), a natural CPU-limit exit with frozen §7.2 evidence, a signal,
   or peer-allowance expiry → `Crashed` (CPU reason `cpu_time_limit`, memory reason
   `memory_limit`); a judge
   that cannot start (`NotStarted` other than `CancelledBeforeStart`) is
   infrastructure (§6.4). Then the cleanup rule above.
2. **Presence and decoding**: the report read above; an XML declaration at
   the start (`<?xml version="1.0" encoding="E"?>`) declares E, compared
   ASCII case-insensitively with `windows-1251` and `UTF-8`; without a
   declaration the report is UTF-8. Any other E, or bytes not valid in E
   (UTF-8, or the windows-1251 byte `0x98`, which is unassigned) →
   `ReportInvalid`.
3. **Well-formedness**: XML 1.0 with one root element; a document type
   declaration, a processing instruction other than the declaration, or an
   entity reference other than the five predefined entities and character
   references → `ReportInvalid`.
4. **Schema**: root element `result`; attribute `outcome` required, with a
   value from the tested header's outcome list; `points` present iff
   `outcome = "points"`, `pctype` present iff `outcome =
   "partially-correct"`, no other attribute; content is character data
   only (the message), no child element; `points` matches checkers design
   §4 (`[0-9]+(\.[0-9]+)?`, at most 18 significant digits, leading zeroes
   of the integer part not counted, at most 9 fractional digits, no sign
   or exponent, 0 ≤ raw ≤ scale), never clamped → else `ReportInvalid`.
5. **Support**, checked separately: the exit code is one of 0, 1, 2, 3, 7
   (else `ProtocolUnsupported`); the outcome is one of `accepted`,
   `wrong-answer`, `presentation-error`, `fail`, `points`, and `points` only
   with a points `scoring` (else `ProtocolUnsupported`; `partially-correct`
   included).
6. **Agreement**: (0, `accepted`) → `Passed`; (1, `wrong-answer`) →
   `Failed{WrongAnswer}`; (2, `presentation-error`) →
   `Failed{PresentationError}`; (3, `fail`) → `CheckerFailed{DeclaredFail}`
   (`Failed(DeclaredFail)` for a session judge); (7, `points`) →
   `Scored{raw, scale}`; any other supported pair → `ReportInvalid`
   (disagreement).

For the interactor, an `Ok` result outside its authority row (checkers
design §6.3: any score unless `checking = "interactor"` with points
scoring) is `ProtocolUnsupported`, attributed to its exit; the row check
never applies to `fail`. The **message** is the report's character data,
decoded and converted to UTF-8; the report keeps its first 4 096 bytes, cut
at a character boundary (report contract §4.6). The judge's stderr is a
**diagnostic** only (its first 1 024 bytes kept), never a fallback for the
message. A prebuilt binary built with custom exit remaps or the
unexpected-EOF option cannot be detected from its output: the profile is a
declared default and the report states `provenance: declared`.

**`simple` checker** (checkers design §2.2): apply execution stage 1
first, including memory evidence at any status → `Crashed`. Otherwise,
exit 0 → `Passed`, exit 1 →
`Failed{WrongAnswer}`, any other exit code, a signal or an own limit →
`Crashed`; the message is the stderr (first 1 024 bytes kept). An exit
status cannot reveal intent (an unhandled exception that exits with 1
looks like a wrong answer); authors who need the distinction use `testlib`
or a wrapper. Not available for interactors.

**Validators** (checkers design §2.3) run once per test, before that test's
solution run, and never yield a solution verdict. A run class
`memory_limit` is `validation_failed` for `testlib` (B5), or a validator
crash with reason `memory_limit` for `simple` (B7), even at raw exit 0.
Otherwise:

- `testlib`: exit 0 → valid; any other termination (exit code, signal, own
  limit) → "validation failed (invalid input and validator error are
  indistinguishable)": `TestDataError`, stderr kept.
- `simple`: exit 0 → valid; exit 1 → invalid input, `TestDataError`; any
  other exit code, a signal or an own limit → validator error, `Crashed`.

A test whose validator did not report its input valid admits none of its
other runs (report contract §2.1 `skipped{input_not_validated}`).

**Sessions.** The job builds the session from the solution's run stage
(stdin and stdout connected), the interactor's role stage, the solution's
effective deadline, the allowances, the mode and the idle setting of
configuration contract §9.1.6, with the *fixed* caps of checkers design
§5.5; in relay mode the transcript goes to `<interactor run>/transcript/`.
The supervisor records the execution facts (checkers design §6.1 items
1–4, 8); the job adds the judge facts (`ValidationDone`, `CheckerSkipped`,
`AuthorityComplete`, items 5–7) and the follow-up checker's facts to the
same record, takes the checker start decision once (item 6), and the
closed record is reduced by report contract §2.12. A pair, or a follow-up
checker, whose creation returns `Transferred` (§3.4) yields a
**cancellation snapshot**, not a closed record: it is reported as
cancelled without reduction (report contract §2.12 I3).

**Judge scratch.** Each judge run's staged copies (`input`, `output`,
`answer` and its declared assets; they duplicate retained files) are
removed right after its report and `tout` were read, before its `cwd/` is
measured (above); once a test's verdict is derived and it is `passed`, its
session transcript and its extracted `tout` are removed too. The
extracted report, the extracted `tout` of a test not `passed`, and every
file a judge wrote in `cwd/` (unless cleared as above) are kept with the
run. Bytes are released after
the removal is confirmed; a failed removal is a `judge_scratch` warning
(report contract §4.10) and never changes a verdict.

### 2.2 Deterministic-build cache execution

The cache is opt-in and best-effort (C §9.3). It cannot guarantee freshness
for undeclared external dependencies. A lookup happens only after capture
and ordinary plan validation. Every build gets a build id independently of
execution/run ids (report §3.4). A hit is `succeeded` with provenance, never
a `cached` run class or a synthetic supervisor execution. A failed build
is never published, and no dependent run uses an old output after failure.

**Key.** SHA-256 over the following canonical, versioned sequence. Framing
uses §2 little-endian `u64`, counted vectors, length-prefixed byte strings
and native encoding; fields occur in the order listed:

1. ASCII `cpf-build-cache-v2`, OS and architecture tokens, the absolute
   cache root as located (native string), and user salt;
2. the fully composed build recipe: resolved program path, executable
   SHA-256 (§2 program identity), argv, cwd, the **keyed environment**
   (below) sorted by native name bytes, stream policies, deadline and local limits;
3. the artefact kind: `file` with its name, or `dir` with its required paths
   in declared order; language name, selected profile name (the
   empty string for no profile), then effective entry;
4. all captured target files (including support/solution files and, for a
   role, assets): count, then native relative path, mode and content SHA-256,
   in native path byte order. A file present in two declared lists is encoded
   once; the declarations/lists in configured order are also encoded.

**Keyed environment.** The final environment is inherited from cpf's own
(configuration contract §4.3) and carries per-terminal values (`OLDPWD`,
`SHLVL`, `SSH_AUTH_SOCK`, terminal and multiplexer session variables) that do
not affect builds; hashing it whole would make keys differ between shells.
The key therefore covers, by name and final value (absence encoded as
absent): (a) the fixed allowlist `PATH`, `LANG`, `LANGUAGE`, every `LC_*`,
`TZ`, `SOURCE_DATE_EPOCH`, `CC`, `CXX`, `CFLAGS`, `CXXFLAGS`, `CPPFLAGS`,
`LDFLAGS`, `CPATH`, `C_INCLUDE_PATH`, `CPLUS_INCLUDE_PATH`, `LIBRARY_PATH`,
`LD_LIBRARY_PATH`, `DYLD_LIBRARY_PATH`, `DYLD_FALLBACK_LIBRARY_PATH`,
`SDKROOT`, `MACOSX_DEPLOYMENT_TARGET`, `DEVELOPER_DIR`, every `GCC_*`,
`COMPILER_PATH`, `GCC_EXEC_PREFIX`, `JAVA_HOME`, `CLASSPATH`,
`JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS`, `JDK_JAVA_OPTIONS`, `RUSTFLAGS`,
`RUSTC`, `RUSTUP_TOOLCHAIN`, `CARGO_HOME`, `RUSTUP_HOME`, `GOPATH`,
`GOROOT`, `GOFLAGS`, `PYTHONPATH`, `PYTHONHOME`; (b) every name set or
removed by an effective `env` / `env_remove` map of the stage (configuration
contract §4.3); (c) every name listed in `[build] cache_env` (array of
names, default empty). Other inherited variables are not keyed: a build
whose output depends on them is outside the cache's best-effort guarantee
(documented; `--no-cache`). Injected `CPF_*` variables are excluded (cpf
sets them per job). The full environment is still recorded in `spec.json`.

The recipe is expanded using **typed path slots**, before native string
rendering: `source(relative-path)`, `output(relative-path)`, `cwd` and the
stable-work-root slot. S §6.6 defines their complete JSON wire variants,
recipe fields and validation. Literal text is encoded as literal, never searched
and replaced for a job id. Thus the key has no circular dependency on its
own pathname. Expansion of a source slot renders
`<cache>/builds/<key>/build/inputs/<relative-path>`, output renders
`…/build/output/<relative-path>`, cwd renders `…/build/cwd`. Only cpf-owned
slots get this treatment; a job-specific value supplied literally in the
environment remains in the key. No rewriting of built binaries or of
literal user paths is attempted. The full rendered invocation is still
recorded in `spec.json` with its ordinary spec digest, distinct from the
cache key. The built executable's identity is checked again before spawn;
an observed identity change abandons this lookup and rebuilds with a new
key, rather than publishing under an obsolete executable digest.

**Miss.** Acquire that key's exclusive lock (S §6.6). Recheck for an entry,
then create a fresh stable `build/` tree at the paths above, copying only
captured files with their captured modes. It is never a compiler working
directory reused from a failed build. Supervisor stdout/stderr/spec/record
remain in the job's run directory; only build inputs, cwd and outputs use
the stable path. Apply normal build deadlines, phase-4 declaration checks,
and `build_bytes`. Copy the validated artefact into the job output root,
hashing it there; only the copy is used by subsequent executions. A build
that fails has diagnostics and outcome from this invocation and no entry.

**Hit.** Pin under the same key lock, validate manifest/key/declaration,
copy exclusively into the fresh job `builds/<build-id>/`, bounded by the
current `build_bytes` and job retention reservations, then verify the
complete copied tree's digest and modes before releasing the pin. No run
slot, run id, wall/CPU usage or supervisor record is fabricated. Current
generated-program validation still applies. A corrupt/unsafe entry is
evicted while locked and treated as a miss, with a warning. A changed
declaration or lowered `build_bytes` cannot authorise an oversized hit.
Job destination I/O/reservation failure is infrastructure (10), not a
corrupt-entry miss that retries endlessly. A cache read/publication failure
falls back to a fresh job-local build with a warning; it never permits an
unverified artefact to run. A publication failure after a miss is not a
read failure: that miss already built afresh in this invocation, and the
verified job copy stays in use with a warning and no entry; nothing is
rebuilt. Cancellation stops lookup/copy/build normally.

**Artefact identity.** For a file, record byte count, mode and SHA-256 of
the file used. For a directory record every directory (including empty
ones) and regular file in the complete tree, sorted by native relative-path
bytes; root path is empty. Each row has type, path and mode (Unix permission
bits `mode & 0777`; no ownership/times), and for files byte count and
SHA-256 (exact `TreeEntry` fields and portable Windows modes: S §6.6).
Tree SHA-256 covers `cpf-artifact-tree-v1`, count and each row in
that order with §2 framing. Links, special files, duplicate/colliding paths,
more than 4 096 rows or a manifest over 1 MiB make a fresh result
**uncacheable**; normal build validity still decides success. No incomplete
tree manifest is stored. Directory bytes are the sum of regular-file bytes.
The report always carries the digest actually used, also on an ordinary
uncached successful build; an unmanifestable successful directory has
`artifact_digest: null` with a warning, never a claimed complete digest.

### 2.3 Two-pass execution

For `run_twice`, a validated test runs: validator → solution pass 1 →
optional bridge → solution pass 2 → effective final checker/comparator.
Both passes use the same built solution with `CPF_RUN=1` / `2` injected
last. Pass 1 reads frozen test input. Pass 2 is a fresh process and empty
workspace, reading a verified immutable copy of pass 1 stdout or the
successful bridge's stdout. It inherits no files, descriptors, environment
mutations or memory from pass 1. Staging reserves the input's exact bytes;
failure is `NotStarted{Setup}` infrastructure. Only a complete frozen
capture from a successful predecessor is eligible as input.

The bridge is stage `Bridge`, role `bridge`, a judge with testlib exit and
report protocol (checker parsing rules, including exit/report agreement).
Append `<input> <output> <answer> <report> -appes`, stdin null: `input`
is original test input, `output` pass 1 stdout, and `answer` is a fixed
empty compatibility file for testlib registration. A bridge transforms
input/pass-1 output independently of a reference answer; ordinary answer
policy applies to the final checker only. Its stdout is the proposed pass 2 input, captured under its own
Kill cap; it is not an ignored checker stream. Exit 0 plus a valid `ok`
report authorises it. Exit 1/`wa` rejects with `wrong_answer` and the
bridge message; exit 2/`pe` yields presentation error. Points from a bridge
are `ProtocolUnsupported`, even on a points problem. Exit 3/`fail`, invalid
protocol/report, crash, signal, deadline, memory/CPU or output limit produce
`checker_failed` attributed to bridge (own limits/crash class `crashed`).
Start, staging, extraction, capture and cleanup infrastructure failures
remain infrastructure; cancellation remains cancellation. Unverified
cleanup prevents consuming bridge stdout (`unchecked{checking_unverified}`)
even if its testlib report says `ok`.

The final checker receives original input, answer and pass 2 stdout. With
`checker_run1 = true`, cpf also stages pass 1 stdout as `run1` and appends
its absolute path **after** ordinary profile arguments; the declared
checker must accept that extension (for testlib, a wrapper removes it
before registration). No undeclared extra argument is supplied. Compare
uses only pass 2 stdout. Every stage has its own deadline, capture caps,
local limits, usage and record; two-pass never sums CPU for enforcement.

Report §2.17 supplies the reduction. A failing stage prevents admission
of later stages (`skipped{not_eligible}`); no diagnostic final checker runs
on an unsuccessful pass. Cancellation/closed admission use the existing
stronger skip reasons. Pass 1 RE/TLE/MLE/OLE determines the test before a
bridge can reject; bridge failure/rejection precedes pass 2; pass 2 precedes
final checking. Validator semantics and job-wide infrastructure/internal
and cancellation precedence remain unchanged. Bridge bytes never become
an answer in stress: brute pass 2 supplies it under stress §3.5.

## 3. Ownership

### 3.1 Rules

1. Exactly one owner at a time holds each run's resources: the root's
   identity (pid / pidfd / kqueue registration / process handle), the
   containment unit, every pipe end, every sink, every worker thread, every
   storage reservation. Ownership moves only by explicit transfer, exactly
   once. Transfer is non-blocking and allocation-free (a pre-reserved slot,
   §3.3).
2. Only `supervisor::sys` may wait on a child. Waiting on `-1` or on a process
   group is forbidden program-wide. `SIGCHLD` keeps `SIG_DFL` and
   `SA_NOCLDWAIT` is never set.
3. `tokio::process`, `std::process::Child::{wait, try_wait, kill}` and crates
   that spawn or reap children are not used; Tokio's `process` feature is off
   and CI checks it. On Unix, `std::process::Command::spawn` is an
   **authorised creation transaction**: if it returns `Err`, `std` has already
   reaped any child it forked; ownership begins at `Ok`. The returned
   `Child` is decomposed into pid and pipe ends and forgotten. Re-audited when
   MSRV or the toolchain changes.
4. `NotStarted` means "the target program did not start executing", not "no
   OS process ever existed".
5. **No unreaped root is ever released.** A finalized or persisted record
   does not end ownership of the root; only a successful consuming wait
   (Unix) or closing the process handle after it is signalled (Windows) does.
6. **Signalling capability**: numeric `killpg(pgid)` is allowed only
   while the root is known unreaped. The supervisor clears the capability
   flag, under the live-run registry lock, **before** the consuming `wait4`.
   Any wait error that means identity protection may be lost (`ECHILD`, or
   any error other than `EINTR` from a consuming wait) clears it at once,
   sets status `Unknown` and cleanup `Unverified{ObserverFailed}`.
   Windows: `TerminateJobObject` is allowed while the run owns the job
   handle, regardless of root state. For a Linux cgroup run, the registry
   also owns a directory handle for cgroup signalling until verified empty;
   normal kill requests and transfer apply cgroup teardown in addition to
   any still-valid process-group signal. Cgroup cleanup remains valid
   independently of the pgid flag. Clearing that flag before reap never
   authorises later numeric pgid use. Force exit uses only owned signalling
   capabilities, never the state name; it does not wait for a recursive
   cgroup walk (as with other physical cleanup at force exit).

7. `cpf ui` is a separate process mode. It never initialises the supervisor
   and starts no target program. Its only children are `cpf` processes and
   the user's editor. Its `cpf` children are created only in
   `src/ui/runner.rs`; both the UI and `cpf edit` create the user's editor
   only through the shared foreground function in `src/editor.rs`. The UI
   creates `cpf` background children with `std::process::Command::spawn` in a new process
   group; for those children alone it may use `Child::{try_wait, wait, kill}`.
   The user's editor and foreground console runs inherit the terminal after
   the UI restores it; `Command::status` waits for that one foreground child.
   It signals a `cpf` child's process group only while that child is known unreaped,
   never waits on `-1` or on a process group, and keeps `SIGCHLD` at
   `SIG_DFL`. `cpf edit` likewise inherits stdin/stdout/stderr and waits for
   its one foreground editor child, preserving the invocation's current
   directory. It never initialises the supervisor, creates a job or runs
   hooks. Rules 2–3 apply to every other module and to every process
   that initialises the supervisor.

### 3.2 Supervisor states

```
Prepared → Creating → Running → Terminating → RootObserved → Reaped → Frozen → Finalized
                 \                                                        \
                  → NotStarted                     any state ≥ Running ───→ Transferred
```

| State | Owns | Drop of the public future does |
|---|---|---|
| Prepared | pipes, sinks, reservations | release them; `NotStarted{CancelledBeforeStart}` |
| Creating | creation in progress (§3.4) | publish cancel; the creation thread finishes, then the kill path runs |
| Running | everything | request termination, transfer |
| Terminating | everything, kill sent | transfer |
| RootObserved | root unreaped (Unix) / handle (Windows); signalling capability set | transfer |
| Reaped | pipes, sinks, workers, job handle (Windows); signalling capability **cleared** | transfer |
| Frozen | capture outcome fixed; possibly a stalled writer and its reservation | transfer |
| Finalized | record in memory; nothing else unless something was transferred | nothing |

Dropping the public future always counts as cancellation of the run; the
cleanup service finalizes the outcome in memory, publishes it through the
transfer ticket and releases resources. With no live engine to persist it,
the record is best effort: cleanup owns no persistence queue. `cpf fsck`
reports the schema of each run file present (`valid schema 1`); it does not
diagnose an absent `record.json`.

### 3.3 Cleanup service and global bounds

- One process-wide service owns transferred resources. Its single
  **polling thread** is created when `cpf` starts (start-up fails cleanly
  otherwise) and never blocks: it observes and reaps transferred roots by
  polling with backoff (Unix `waitid(P_PID, pid, WEXITED | WNOHANG |
  WNOWAIT)`, then `wait4(pid, WNOHANG)`; Windows `WaitForSingleObject(process,
  0)`) and receives completions from transferred workers. It is also the
  recovery route for every observer failure; the cleanup path never needs a
  new thread.
- Bounds (*fixed*): **4** cleanup slots and **32** credited supervisor worker
  threads (cleanup, creation, persistence, sinks, forwarders, transcript
  writers and post-run cwd workers). The fixed process/command threads
  `cpf-control`, `cpf-stdout`
  and `cpf-stderr` (at most one each) are outside the credits: the process-wide
  maximum is 32 credited threads plus these three. Every
  admitted run holds a slot from admission to resources released, so at most
  **4 runs are admitted concurrently** (an interactive pair needs 2).
- **Helper hosts** use the same credited creation threads and run slots;
  the helper-specific admission and sinks are defined under Helper operations
  above (`ClipboardHelper`, `BrowserHelper` and `DoctorProbe`). An async memory-capture reader
  adds no worker credit.
- **Workers** (except the post-run cwd worker below, all created before
  any child exists): per job, one
  creation thread and one persistence thread, created at job start after
  reserving their 2 thread credits atomically from the 32 (failure: credits returned, the
  job does not start, nothing to recover). Job threads hold no cleanup slot;
  their credits return when the job's threads have exited, or pass with a
  stalled persistence thread to the cleanup service (§6.2), which holds it
  without a cleanup slot until the thread has exited. Per run, at admission: the
  Windows waiter, one sink worker per `File`/`Forward` stream, the stdin
  forwarder in raw mode, and the macOS memory sampler (§4.2) when needed. Unix observers need no thread (pidfd / kqueue, or
  polling, §4.1).
  A solution run with `io.output` (§5.6) also gets,
  at admission, an **output-file worker**, credited and created like a
  sink worker, with the same failure (`NotStarted{CleanupCapacity}` or
  `NotStarted{Worker}`) and transfer rules: a transferred output-file
  worker completes its own blocking operations (its partial copy
  included) before reporting to the cleanup service, whose poller only
  receives the completion and releases the credit and reservations.
  After run finalization, cwd measurement and clearing use one additional
  per-run worker credited from the same 32, with the creation worker's
  join/transfer machinery and no run slot (S §6.4). A separate worker keeps
  later run setup off a stalled walk's FIFO. A job holds at most one such
  worker at a time, so a stalled filesystem pins one credit per job, not one
  per run; a run whose job still has one running records
  `cwd_unmeasured{reason: timeout}` without starting another. Credit or thread
  creation failure is diagnostic `cwd_unmeasured{reason: io}` and does not
  refuse the run.
- **Admission:** before entering `Creating`, a run reserves atomically and
  without blocking one cleanup slot (with its transfer-queue entry) and its
  thread credits, then creates its workers. Reservation failure →
  `NotStarted{CleanupCapacity}`; worker creation failure →
  `NotStarted{Worker}`, workers created so far stopped, credits returned.
  Nothing is left reserved.
- Closing a job's creation queue hands its thread handle and credit to the
  cleanup poller without taking a run slot or waiting for setup I/O. The
  poller releases the credit only after joining the finished thread.
- Credits and the slot are returned only at **resources released**. A run
  whose root is never reaped (uninterruptible sleep) or whose writer never
  returns keeps its slot for the life of the `cpf` process; this is reported
  (`ReapTimeout`, `WriteStalled`), and further runs are refused once all
  slots are held.
- **Iterations.** A stress job admits its iteration runs
  one iteration at a time (stress contract §6.2): the first run of an
  iteration is not admitted before the previous iteration is retired, and
  retirement waits for every run of the iteration to reach resources
  released, up to the retirement deadline (§5.5); past it the job admits
  nothing more (stress contract §6.4). Each iteration run reserves its slot
  and credits by the rules above. At most 2 iteration runs execute at once
  (a session pair: each run is created only after the previous record is
  final), but every run of the live iteration may hold its slot until
  resources released, so the 4-slot bound caps the holders and a refusal
  (`NotStarted{CleanupCapacity}`) stops the job, never memory growth. An
  iteration run's metadata reservation (§5.4) is owned by the live
  iteration until retirement hands it to persistence or releases it unused
  (stress contract §6.2).

#### Opt-in concurrent tests

`cpf test --jobs N` accepts decimal integers 1–4, default 1, for this invocation
only. Builds finish before test groups start. A group contains every plan item
of one test, including validator, passes, bridge, interactor and checker.
Groups start in plan order, with at most N in flight. In addition, a FIFO
weighted gate has capacity 4: batch, judged and two-pass groups take 1;
interactive groups take 3 for the pair and optional checker. Acquire the whole
weight before starting; a heavy head waits without allowing later groups to
pass it. Return the weight only after every run's physical resource-release
observation confirms that its admission slot is free. Supervisor admission
continues to refuse immediately when capacity is unavailable.

In concurrent mode, `cwd::finish` and judge-scratch extraction/removal share
one async mutex per job. A second caller waits for the physical walker,
including one whose waiter timed out, before starting its own deadline.
Sequential mode retains its existing stalled-walker refusal behaviour.


### 3.4 Creation

- Each job's or helper host's **creation thread** (§3.3) performs every potentially blocking setup step in order: opening stdin and
  sink files, creating pipes, the job object (Windows), the OS creation call.
  Async code never performs them.
  Run-directory creation, recipe resolution (deferred program completion and
  staging for cwd), and post-build validation also run on the creation thread.
  Cancellation interrupts the first two at step boundaries (the run is
  `NotStarted{CancelledBeforeStart}`, report contract §4.5); post-build
  validation is awaited, since it decides the build result.
- Per run, `committed` and `cancel` are atomics. The creation thread checks
  `cancel`, sets `committed`, calls the OS creation function. Cancellation
  sets `cancel` and returns **without waiting**; if `committed` was set, the
  creation thread registers the child under the registry lock as soon as
  creation returns and then runs the kill path through cleanup transfer.
  Unless creation's reply has already arrived (the run then continues and
  its wait runs the kill path), the caller receives `Transferred`:
  cancellation occurred during committed creation, and whether a child
  exists is unknown at return time. The live
  job persists this record and its report through the ordinary engine path;
  cleanup's later ticket outcome does not replace the finalized record.
  Connected-pair creation follows the same rule for both runs.
- `setup_duration` (first setup step to end of creation) is recorded and is
  **outside** the deadline guarantee. The deadline timer starts when creation
  returns.
- The job does not wait for that kill path either: its orderly exit can come
  first. A child registered at creation return is killed through its
  signalling capability by orderly re-raising and by force exit (§8.2).
- Neither orderly exit nor force exit (§8.2) waits for a creation in
  progress. Narrowed guarantee: a child that is not yet registered (its
  creation call still running, or returned but not yet published in the
  registry) may survive the exit of `cpf` on Unix, for an unbounded time;
  there is at most one per job, since each job has one creation thread. On
  Windows it dies with its job when `cpf` exits (kill-on-close).

### 3.5 Inheritance

All handles and descriptors `cpf` creates are non-inheritable /
close-on-exec, except the child ends of the standard streams (including a
null stdin handle), created per run and handed only to that run. On Unix,
descriptors used to set up the standard streams stay CLOEXEC until `dup2`
onto 0–2 in the child. At start-up `cpf` marks every inherited descriptor
≥ 3 close-on-exec (Linux `close_range(3, ~0, CLOSE_RANGE_CLOEXEC)` on ≥ 5.11,
else iterate `/proc/self/fd`; macOS iterate `/dev/fd`).

## 4. Lifecycle per OS

After every failure the text names who keeps observing and reaping; the
"kill path" always uses an observer that exists. **Exit check** means
a non-blocking check of whichever observer the run actually has: pidfd
`poll` (timeout 0), `kevent` (zero timeout), one polling step, or
`WaitForSingleObject(process, 0)`.

### 4.1 Linux (kernel ≥ 5.4)

**Cgroup probe and process-wide initialisation.** Before the process's first
spawn, resolve its actual cgroup v2 mount and own path from
`/proc/self/cgroup` and `/proc/self/mountinfo`; probe interfaces, never
`uname`. Recheck usability per job against the saved original mount/base,
not a newly resolved `supervisor/` path. The sole-process check and migration
apply only at initialisation; later jobs reuse that owner subtree.
Usable delegation for memory requires the `memory` controller in the parent's `cgroup.controllers`, writable own cgroup,
no process there except cpf, permission to enable `+memory` in both
`<own>/cgroup.subtree_control` and `<own>/cpf-<pid>/cgroup.subtree_control`,
and writable `cpf-<pid>/cgroup.procs` (the common migration ancestor).
A shared manager-owned cgroup is never rearranged. Supported examples:
`systemd-run --user --scope -p Delegate=yes cpf …`, a container with a
delegated writable subtree, or a CI-prepared directory.

An explicit `CgroupPids` independently requires `pids` in the available
controllers and permission to enable `+pids` at every node on the same
path, writable leaf `pids.max` and readable `pids.events.local` or
`pids.events`. With both limits, enable `+memory` and `+pids` together at
the internal nodes, never on the run leaf (it contains processes). A pids
limit alone uses the same delegated owner/supervisor/leaf lifecycle; memory
accounting stays optional even when the memory probe succeeds. Set
`memory.oom.group` only for a memory-enabled leaf. Never require memory
support merely to install pids, or substitute a per-user `RLIMIT_NPROC`.

**Planning versus installation.** With an explicit `CgroupMemory` or
`CgroupPids` limit,
unsupported capability, missing required interfaces or absent delegation
found in phase-3 planning is a configuration refusal (`UnsupportedLimit`,
exit 7), before admission. Planning probes do not enable controllers or
move cpf. After admission, initialise once, serialised before any spawn:
exclusively create `<own>/cpf-<pid>/supervisor`, move cpf there, then enable
the usable/requested controllers in `<own>/` and `cpf-<pid>/` (`+memory`
when memory is usable, `+pids` when requested). This empties the internal nodes,
satisfying cgroup v2's no-internal-processes rule. Required controller enabling,
supervisor migration, leaf creation and other required installation failures
after admission with a configured cgroup limit make that run `NotStarted{Limit(errno)}`,
including capability/permission loss since planning; never fall back or
reclassify that admitted run as a configuration refusal. A later job may
need an additional controller: enable it on those same empty internal nodes
under the process-wide setup serialization before creating that job's leaf;
never redo migration or rearrange existing run leaves. Required-controller
failure follows the same post-admission rule.

For a pids-only request, failure of optional memory setup disables memory
accounting and continues with the pids-enabled leaf. Required ownership,
containment and pids installation failures remain `NotStarted{Limit(errno)}`.
This includes optional `+memory` enabling or `memory.oom.group` setup failing
after a successful probe; keep the pids controller and its leaf usable,
and record the unavailable memory measurement's reason as below. An explicit
`CgroupMemory` request retains the strict failure rule for memory setup.
For accounting and exit evidence, a leaf is memory-enabled only after memory
setup succeeds; a pids-only continuation does not read memory counters even
if `+memory` remains enabled.

Without a configured cgroup limit, **any** probe or setup failure
selects the non-cgroup process-group path (with optional `RLIMIT_AS`), with
measurement `reason` recorded: `not_delegated` for unusable delegation,
`interface_unavailable` for a required missing interface, `accounting_failed`
for other setup errors. No partly configured leaf is used. Do not move
other processes or leave partially enabled run admission. On every failed
setup that cannot proceed, retain the marker, lease and any created
ownership resources for the cleanup service until safe release. If cpf was
already moved, retain its supervisor directory until process exit; never move it back into an
internal node with an enabled controller. Child placement is a separate
child-side installation step during spawn: its phase-pipe failure is always
`NotStarted{Limit(errno)}`, with no retry on the non-cgroup path.

`ClipboardHelper` and `BrowserHelper` keep their handoff/`Released` lifecycle and
use no run cgroup or memory sampler; their specs request no measurements
or local limits (memory, pids or CPU). If a helper is the process's first spawn
and no leased job marker can be prepared, select the process-group
fallback for that process before spawning; do not initialise cgroups later.

`DoctorProbe` also uses no run cgroup or memory sampler: like the
clipboard, it has no leased job marker and requests no measurements or
local limits. It uses the same first-spawn process-group fallback rule
above, but always keeps normal containment cleanup (steps 6–7), never
`Released`.

Each ordinary run gets an exclusively created `cpf-<pid>/run-<n>` leaf (`n` a
process-wide, monotonically increasing checked `u64`, never reused).
Set and read back `memory.oom.group = 1` before placement for a
memory-enabled leaf, even without an explicit memory limit. When requested,
set `pids.max` to the configured task count and read back exactly that
numeric value on this leaf before placement; mismatch is installation
failure. The parent is never capped by the run's `pids.max`. Leaf setup
follows the phase rules above: optional memory setup failure on a pids-only
request disables memory accounting and continues on the pids-enabled leaf;
required setup failure with a configured cgroup limit is
`NotStarted{Limit(errno)}`. Without a configured cgroup limit, fall back
with the reason recorded and keep partial ownership for cleanup.

**Ownership and recovery.** Cgroupfs cannot hold ordinary marker files.
Keep the ownership marker in the job's existing leased run directory as
`cgroup-owner.json` (≤ 4 KiB, within its metadata reservation), before
moving cpf or creating any run leaf. Its JSON members, in order, are
`version: 1`, `uid: u32`, `pid: u32`, `start_time_ticks: u64`
(`/proc/<pid>/stat`), `boot_id` (the 36-byte boot UUID), `mount_id: u64`,
`mount_root: ns`, `owner_path: ns` (absolute native paths, report contract
§3.3). Integers use report wire types. Serialize and check the 4 KiB bound
before mutation; failure follows the phase rules above (configured limit:
post-admission `NotStarted{Limit(errno)}`; otherwise fallback with reason).
Further jobs in this process refer to that first marker; keep its lease until all process-wide cgroup resources are
released. Recovery, before initialisation, considers only markers under
inactive job leases in this workspace. Open markers without following
links; require a regular file owned by this uid, a supported version, and
a matching mount/path and `cpf-<pid>` basename. Require a different boot
id or proof that the recorded pid/start-time identity is gone; uncertainty
means leave it alone. On the same boot, a live pid (including a reused pid
with a different start time) is conservatively left alone. Require `cgroup.events populated 0` for the entire
owner subtree. Only then remove empty descendants bottom-up and the stale
owner, then its marker. Never kill stale members, adopt an unmarked
name, or remove a live/reused-pid owner. Remove run leaves only after
confirmed emptiness and final accounting reads; removal failure retains
ownership for recovery, without changing a confirmed cleanup result.

1. Admission (§3.3). Creation thread: open stdin source, create
   stdout/stderr pipes (`O_CLOEXEC`, parent ends non-blocking); for a cgroup
   run pre-open the leaf's `cgroup.procs` CLOEXEC for writing.
2. Commit, spawn with `Command`, `CommandExt::process_group(0)`. The
   `pre_exec` closure writes exactly `0` to that pre-opened fd (self-placement,
   kernel ≥ 5.4) before exec, and calls `setrlimit(RLIMIT_AS, …)` when
   requested, and `setrlimit(RLIMIT_CPU, …)` with soft = configured seconds,
   hard = soft + 1 when requested. Before allowing this pre-exec path,
   verify/document that the supported Linux libc and macOS libc
   `setrlimit` implementation is a plain syscall wrapper (the same audit
   applies to `RLIMIT_AS`); no locks, allocation or runtime machinery.
   Unsupported/unverified implementation is a phase-3 refusal.
   Only async-signal-safe operations, no allocation; retry
   `EINTR`, a short placement write is failure. This places the child before
   any user code or descendants, without a spawn-then-move race.
   On placement or limit failure write a phase byte and errno to a CLOEXEC
   **phase pipe** created for this spawn, then return the error (short
   write without errno uses `EIO`). When spawn returns `Err`, the creation
   thread reads the pipe without blocking: a phase record →
   `NotStarted{Limit(errno)}`; none → `NotStarted{CreateFailed{api: "spawn",
   raw_error}}`. Inherited soft/hard address-space and CPU limits are sampled at
   admission and kept in `InstalledLimit`. Close the placement fd on every
   parent path; no descriptor survives exec except standard streams.
3. Register the child (pid = pgid, signalling capability set). Close child
   ends.
4. Observer: `pidfd_open(pid, 0)` (valid for an exited, unreaped child). On
   **any** error the supervisor **polls** instead, without a thread:
   `waitid(P_PID, pid, WEXITED | WNOHANG | WNOWAIT)` with backoff 1, 2, 4 …
   10 ms (observes exit without reaping; adds ≤ 10 ms to observation,
   recorded in `Timing.observer`). `ENOSYS`/`EPERM` record
   `Note::ObserverFallback`; other errnos `SupervisorError::Register(errno)`.
   `EINTR` is retried; any other `waitid` error applies §3.1.6.
5. Start stream readers (§5). Wait for: exit readiness, deadline timer,
   cancellation, budget-exceeded signal (§6.3 for simultaneous readiness).
6. **Root exited** (RootObserved): after observing root exit and **before**
   recording the session's `RootExited`, read the run leaf's
   `memory.events.local` once for a memory-enabled leaf, taking `oom` and
   `oom_kill` from that same snapshot. Set `RootExited.memory_limit = (oom > 0 and oom_kill > 0)`
   only on a successful read; otherwise false. With no memory-enabled leaf,
   emit no memory-evidence note: the `peak_memory` measurement's `reason`
   explains the absence. For a memory-enabled leaf with missing counters or
   a failed read, record respectively `memory_events_unavailable` or
   `memory_events_unreadable` in run notes. Reserve the evidence-note slot
   only when one of these tokens or the structured OOM note is emitted
   (report contract §4.5). The frozen
   snapshot also supplies batch memory evidence and the one structured
   `oom_kill_observed{count: oom_kill, oom}` note when `oom_kill > 0`.
   Counters are unsigned `u64` since exclusive leaf creation, with no
   inherited baseline. Never use hierarchical `memory.events`. Both local
   counters positive is the selected evidence rule, not proof of causality;
   status 0 after a child OOM qualifies. A `Stopped` root may carry true,
   but its earlier stop keeps its decisiveness. Use this frozen snapshot
   when recording `RootExited`, before any peer `Teardown(PeerDecided)`
   based on that natural memory exit; no Linux memory stop is invented.
   At the same root-observation milestone, for a configured pids limit,
   read `pids.events.local` `max` when that interface is present; only if
   absent use `pids.events` `max` and record scope `hierarchical` (local
   interface read failure does not fall back). Counters are unsigned `u64`
   since exclusive leaf creation. Read `cgroup.events` in that milestone:
   unless it successfully shows `populated 0`, the pids note is provisional.
   Emit `pids_limit_hit{count, scope, provisional}` only for `max > 0`, with
   scope `local` or `hierarchical`; no new verdict. A missing/malformed/failed
   events read gives no hit note and never infrastructure. Freeze the read;
   later teardown cannot update it. Memory and pids reads share a milestone,
   not an atomic cross-file snapshot. This diagnostic describes task
   creation refusals (`EAGAIN`), including thread creation, not killed tasks.
   Continue the run's own teardown with `killpg(pgid, SIGKILL)`; `ESRCH` fine.
   For a cgroup run also write `1` to `cgroup.kill` when present (5.14+).
   If absent, recursively enumerate descendant cgroups and their
   `cgroup.procs`, SIGKILL every observed pid, and repeat the walk until
   `populated 0` or the cleanup deadline. Do not restrict this walk to the
   process group. Open a pidfd for each observed pid,
   recheck its membership in this cgroup subtree while pinned, then use
   `pidfd_send_signal`; never signal an unpinned or reused numeric pid.
   A disappearing entry is retried; another kill failure is a supervisor
   kill error. In full-record kill attempts, method tokens are
   `cgroup_kill` or `cgroup_recursive_kill`; record one aggregated attempt
   for the recursive operation (result at confirmation/deadline), within
   the existing eight-attempt cap, rather than an unbounded per-pid log. Cleanup verification (§4.4).
   Read final `memory.peak` before removing the empty leaf. Keep the
   local-counter evidence frozen at root observation: later cleanup reads
   cannot rewrite the fact, note or verdict. Unavailable accounting is
   recorded as such, never inferred evidence.
   Clear the signalling capability (§3.1.6),
   then `wait4(pid, WNOHANG)` (retry `EINTR`; `0` after readiness is
   `SupervisorError::Reap`, retried up to the reap deadline, then transfer
   with the root still owned; any other error applies §3.1.6) → status +
   rusage. State Reaped. For a candidate CPU-limit crash, preserve the root exit
   observation's ordering while completing its bounded `wait4` accounting,
   then record `RootExited.cpu_limit` under §7.2's policy. A candidate
   `SIGXCPU`/`SIGKILL` exit needs waited usage before this fact can be
   published. With a CPU limit installed, obtain the non-consuming terminal
   status using `waitid(P_PID, pid, WEXITED | WNOHANG | WNOWAIT)` after exit
   readiness (including pidfd/kqueue readiness); apply the existing wait-error
   rules on failure. Only candidate signals need the exceptional ordering:
   freeze the root-exit counters first, perform the run's own
   containment teardown while its signalling capability is still valid,
   clear that capability and reap, then publish the fact before any peer
   `Teardown(PeerDecided)` or judge extraction. Do not reap and then signal
   a reusable numeric process group. This exceptional crash path does not
   wait for a peer's completion allowance; pending timers/cancellation may
   not overtake the already observed exit. A failed/timed-out wait supplies
   no CPU evidence and retains the existing infrastructure/transfer rules.
   Other natural exits retain the existing drain/teardown order.
7. **Deadline / cancellation / budget:** record trigger, perform the cgroup
   teardown of step 6 when applicable and `killpg(pgid,
   SIGKILL)`, wait for exit readiness up to the reap deadline, then step 6.
   No readiness → transfer with `ReapTimeout`; the cleanup service's polling
   thread reaps when the root exits.

### 4.2 macOS (13+)

Uses Linux’s process-group and phase-pipe lifecycle without cgroup setup,
placement or teardown, with:

- Step 2 also installs `RLIMIT_CPU` in `pre_exec` with the phase-pipe
  failure rule and wrapper audit above. macOS claims this capability only
  once macOS 13+ CI validates soft `SIGXCPU`, hard `SIGKILL`, inherited
  per-process allowances and waited accounting. Until validated, or if CI
  disproves the policy, explicit `cpu_time` refuses in phase 3 (7).
  macOS CI observed soft `SIGXCPU` (24), but a process ignoring it survived
  the hard limit until test cleanup at the 30 s bound; this fails the hard-kill
  policy, so the capability and doctor retain `not_validated`.
  `cgroup_pids` is always unsupported on macOS.
- Step 4: one kqueue (CLOEXEC) per run; register `EVFILT_PROC`, `NOTE_EXIT`,
  `EV_ADD | EV_RECEIPT`. With `EV_RECEIPT` every change returns an `EV_ERROR`
  entry: `data == 0` is **success**, otherwise `data` is the errno.
  `ESRCH` means the root already exited: go to step 6. Other errors:
  `SupervisorError::Register` and polling as on Linux.
  `EINTR` is retried. An exit event is accepted only with
  `filter == EVFILT_PROC`, `fflags & NOTE_EXIT`, `ident == pid`.
- Exit observation MUST NOT reap: kqueue `NOTE_EXIT`, or
  `waitid(P_PID, pid, WEXITED | WNOHANG | WNOWAIT)` on the polling path.
  After observed exit, before any consuming `wait4`, attempt
  `proc_pid_rusage(pid, RUSAGE_INFO_V4)` and read
  `ri_lifetime_max_phys_footprint` for the zombie root. Bracket this
  footprint read with the same `PROC_PIDTBSDINFO` identity/group checks
  specified for samples below; failure makes the final read unavailable.
  Accept only a zero return (success); never read fields after failure.
  M2 must validate this sequence on macOS 13+ CI; an unavailable or failed zombie read uses the
  sampled fallback (§7.1), never a fabricated final peak.
- Step 6: `wait4(WNOHANG)` returning `0` right after `NOTE_EXIT`/`ESRCH` is
  retried with backoff up to the reap deadline; then transfer, and the cleanup
  service keeps polling (the root stays owned, §3.1.5).
- With `PeakMemory` requested or `SampledMemory` configured, reserve one
  sampler thread and its thread credit before creation (§3.3; failure is
  `NotStarted{Worker}` or `CleanupCapacity`). Start sampling as soon as
  creation returns, including an immediate first sample. A monotonic timer
  targets **10 ms = 10 000 µs**, one sample at a time; after a delay skip
  missed ticks (no catch-up burst). Stop new samples at exit observation or
  a committed stop, join at a sample boundary before finalization; transfer
  a still-running sampler and credit with the run at its existing deadline.
  It never delays exit observation, cancellation or deadline enforcement.
  Freeze its aggregate snapshot at logical-record finalization; a
  transferred sampler cannot update the immutable record afterwards.
- A sample enumerates `proc_listpids(PROC_PGRP_ONLY)` with §4.4's validated,
  bounded enumeration, then reads each distinct listed pid once using
  `proc_pid_rusage(RUSAGE_INFO_V4).ri_phys_footprint` (zero return required,
  fields read only on success). **Bracket every footprint read** with
  `proc_pidinfo(pid, PROC_PIDTBSDINFO, …)` before and after it; both calls
  must return the complete structure, identify that pid with the same
  start time (`pbi_start_tvsec`, `pbi_start_tvusec`), and have `pbi_pgid`
  equal to this run's process group. A start-time/pid mismatch, departure
  from the group, or failure of either identity check makes that process's
  contribution missing and the whole sample incomplete, even if its
  footprint read succeeded. Only a bracket-validated root read contributes
  to its sampled peak. Sum validated current footprints with checked `u64`
  addition. This is sequential, non-atomic, and not deduplicated for shared
  pages. Vanished pids, failed footprint reads, enumeration errors/truncation
  and overflow likewise make the sample incomplete;
  an incomplete sample MUST NOT fire a limit. Retain a bracket-validated
  root reading for its sampled peak even if another member makes the
  group sample incomplete.
- The first complete sample whose sum is **strictly greater than** the
  installed `SampledMemory` value sends `MemorySampleLimit{bytes: sum}` to
  the supervisor. After §6.3 arbitration it records the trigger and kills
  the group with SIGKILL. Sampling never includes descendants that left
  the group. Report aggregate counters, not a sample history (§7.1).
- `RLIMIT_AS` is not offered; requests are rejected before spawn (§7.2).

### 4.3 Windows (10 1809+)

1. Admission. Creation thread: stdout/stderr via `CreateNamedPipeW` (unique
   name, `PIPE_TYPE_BYTE | PIPE_READMODE_BYTE`, parent end
   `FILE_FLAG_OVERLAPPED`, non-inheritable, one instance,
   `PIPE_REJECT_REMOTE_CLIENTS`); child end via `CreateFileW`, inheritable.
   Then `ConnectNamedPipe` on the parent end with an `OVERLAPPED` whose
   manual-reset event (`CreateEventW(NULL, TRUE, FALSE, NULL)`) belongs to
   the pipe: nonzero return or `ERROR_PIPE_CONNECTED` = connected;
   `ERROR_IO_PENDING` → wait up to 1 s, then the completion-ownership rule
   below; anything else is failure (`NotStarted{Setup}`). Unresolved
   connection state is transferred with the run's slot. Stdin: file
   opened inheritable, or `NUL`.
2. `CreateJobObjectW` (unnamed, non-inheritable): `KILL_ON_JOB_CLOSE`,
   `DIE_ON_UNHANDLED_EXCEPTION`, optional `JOB_MEMORY` (§7). Associate a
   completion port (wakeups only, §4.4).
3. Attribute list: `PROC_THREAD_ATTRIBUTE_JOB_LIST = [job]`,
   `PROC_THREAD_ATTRIBUTE_HANDLE_LIST = [child stdin, stdout, stderr]`.
4. Commit, `CreateProcessW(bInheritHandles = TRUE,
   EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT |
   CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW)`, `STARTF_USESTDHANDLES`.
   Failure → `NotStarted{CreateFailed{api, raw_error}}`;
   `ContainmentUnavailable` only when the outer job is identified
   (`IsProcessInJob` + its limits) as the cause. Every handle created
   so far is closed.
5. Register (job handle = signalling capability). Close thread handle, child
   pipe ends, attribute list.
6. **Waiter thread** (reserved): `WaitForMultipleObjects([process,
   control])`, `control` an **auto-reset** event. A control signal
   only wakes it to acknowledge "kill requested"; it keeps waiting for the
   process. It ends when the process is signalled or on `WAIT_FAILED`, in
   both cases after acknowledging to the supervisor; its handles are closed
   only after the acknowledgement. On `WAIT_FAILED`:
   `SupervisorError::Wait`, `TerminateJobObject`, and the cleanup service
   polls `WaitForSingleObject(process, 0)`; the handle stays owned. (The
   waiter exists before creation, §3.3.)
7. **Root exited:** `TerminateJobObject(job, 1)`; cleanup verification
   (§4.4). Then `GetExitCodeProcess`, `GetProcessTimes` (lifetime
   measurement only, §6.3),
   `GetProcessMemoryInfo`, final job accounting (`Partial` unless cleanup is
   `Confirmed`).
8. **Deadline / cancellation / budget:** record trigger, `TerminateJobObject`,
   then as step 7; process not signalled by the reap deadline → transfer.
9. Close the job handle last.

**Completion ownership, for every overlapped operation** (reads and
`ConnectNamedPipe` alike): stop submitting → `CancelIoEx` → wait
for the operation's completion (`GetOverlappedResult`, also for
`ERROR_OPERATION_ABORTED`, or when the cancel returns `ERROR_NOT_FOUND`
because it already completed) → only then release buffer, event and
`OVERLAPPED`. An operation still pending at its deadline is transferred,
never freed early. Job emptiness says nothing about I/O completion.

### 4.4 Cleanup verification

```rust
pub enum Cleanup {
    Confirmed,                                // no live member observed by the stated algorithm
    Incomplete { survivors: u32 },            // live members observed at the deadline
    Unverified { reason: UnverifiedReason },  // unavailable, failed, truncated, observer failed
    Released,                                 // ClipboardHelper/BrowserHelper exit without a stop trigger only (helper operations, step 5)
}
```

`Confirmed` means exactly: **the stated algorithm, run after the kill,
observed no live (non-zombie) member of the containment unit other than the
root.** For a Linux cgroup run it instead means a successful read of the
run cgroup’s `cgroup.events` showing `populated 0` (the whole subtree,
including the root). It is no proof against escapes (§1) and implies nothing about I/O
completion. Each algorithm repeats with backoff (1, 2, 4 … ms) until
`Confirmed` or the cleanup deadline; the result at the deadline is final.

Only a **completed scan** of a **supported view**, or a validated cgroup
events read showing `populated 0`, can confirm; anything else
is `Unverified`. A scan observes current state per entry; it is not
an atomic snapshot.

- **Linux cgroup run:** poll the leaf's `cgroup.events` after teardown;
  only `populated 0` confirms. `populated 1` at the deadline is `Incomplete`;
  `survivors` is a saturated `u32` count from a complete recursive pid walk,
  or 1 when no complete count is available (a lower bound). Missing,
  malformed or unreadable events give `Unverified{Io}` or
  `Unverified{Malformed}`. No procfs/pidfd prerequisites apply to this
  confirmation, and process-group emptiness cannot substitute for it.
- **Linux fallback:** prerequisites: `/proc` mounted; **the scan uses procfs's own
  numbering**: the `Pid:` field of `/proc/self/fdinfo/<pidfd>`
  for the root's pidfd is the root's pid in the PID namespace of that procfs
  instance. Since the root is its group's leader, that number is also the
  group's pgid **as procfs reports `pgrp`**, so the scan matches `pgrp` against
  it and excludes the root by it; the pid `spawn` returned is not used for the
  scan, and no namespace equality is assumed (descendants' numbers need not
  match ours). `Pid: 0` (procfs instance cannot see the root) or no pidfd
  (polling fallback) → `Unverified{NamespaceUnknown}`. The Linux cleanup implementation must
  validate this on the supported kernels. The mount options
  in `/proc/self/mountinfo` show no process filtering (`hidepid` absent, `0`
  or `off`); other or unparseable options → `Unverified{ProcFiltered}`. A scan
  iterates every numeric `/proc` entry to the end of the directory and reads
  `/proc/<pid>/stat` into one reused 4 KiB buffer, parsing `state` and `pgrp`
  after the last `)`. Members with `pgrp == pgid`, `pid != root`, state not
  `Z`/`X` are live; entries vanishing during the scan are skipped. This
  includes a complete, parseable stat record with `pgrp == -1`: Linux can
  emit this teardown sentinel when reaping races the read, even if `state`
  was sampled before exit. A record longer than the buffer or unparseable
  → `Unverified{Malformed}`; an I/O
  error other than `ENOENT`/`ESRCH` → `Unverified{Io}`; a scan cut off by the
  deadline → `Unverified{ScanIncomplete}`.
- **macOS:** `proc_listpids(PROC_PGRP_ONLY, pgid, buf, size)`. The wrapper
  returns 0 on error and for an empty list, so `errno` is cleared before and
  checked after the call; the result is a byte count that MUST be a multiple
  of `sizeof(pid_t)`; a result equal to the buffer size may be truncated →
  retry with a doubled buffer (max 64 Ki pids), else `Unverified{Truncated}`.
  For each pid ≠ root, `proc_pidinfo(PROC_PIDTBSDINFO)` (also 0 on error:
  clear and check `errno`) MUST return exactly `sizeof(struct proc_bsdinfo)`;
  then `pbi_status != SZOMB` decides liveness and `pbi_pgid == pgid`
  membership. `ESRCH` = gone; another error or a short return →
  `Unverified{InfoFailed}`; fields are never read from an unvalidated
  result.
  The macOS cleanup implementation must validate this on each supported
  macOS version; where unusable, the result is `Unverified{Unsupported}`.
- **Windows:** the `ACTIVE_PROCESS_ZERO` port message is only a wakeup
  (delivery not guaranteed). Truth is
  `QueryInformationJobObject(JobObjectBasicAccountingInformation)
  .ActiveProcesses == 0`, polled with backoff and queried once more at the
  deadline. Query failure → `Unverified{QueryFailed(err)}`.

`Unverified` is reported and **does not block a pass**; `Incomplete` does
(§6.4). A pass therefore does not imply verified cleanup, and the summary
says so when cleanup is unverified.

## 5. Streams and capture

### 5.1 Pipeline

`pipe → reader → bounded queue → sink worker → sink`, per stream.

- **Readers** are async tasks on non-blocking / overlapped pipe ends, 64 KiB
  chunks. Native results are normalised first, then the rules below
  apply:

  | Native result | Normalised |
  |---|---|
  | Unix `read` > 0; Windows completion with n > 0 | data |
  | Unix `read` = 0; Windows `ERROR_BROKEN_PIPE` | EOF |
  | Windows success with 0 bytes (a zero-byte write) | nothing; resubmit |
  | Windows `ERROR_OPERATION_ABORTED` after our own `CancelIoEx` | expected stop (no loss of its own) |
  | `EINTR`, `EAGAIN`, spurious readiness; `ERROR_IO_PENDING` | retry / wait |
  | anything else | `CaptureLoss::PipeRead(err)`, stream ends |

  Readers never block on a sink, a forwarder or the event consumer.
- **Budget** counts observed bytes, whatever the sink; `u64` with checked
  arithmetic.
- **Storage cap = budget.** Sink admission stops **exactly** at the budget: a
  chunk crossing it is split, the prefix is queued, the rest is not stored.
  Then `Kill` signals the supervisor and `Discard` keeps reading and dropping
  (`CaptureLoss::BudgetDiscard`); either way readers keep observing until EOF
  or drain expiry, so `observed` may exceed `stored`.
- **Queue** to the sink worker: 1 MiB per stream (*fixed*). When full, the
  reader stops reading (the child back-pressures); deadline and cancellation
  are unaffected.
- **Sink workers** are reserved threads doing blocking writes; partial writes
  continued, `EINTR` retried, a zero-byte write is an error. A write, flush
  or close error → `CaptureLoss::WriteError(errno)`; the stream switches to
  discard; the child is never blocked by our failure.
- Sinks are flushed and closed, not fsynced.

### 5.2 Drain and freeze

- **Drain start** (`t_drain_start`): the root reaped, or the run
  transferred. Readers continue until EOF or the **drain deadline**, then
  **stop**: stopped means no further bytes are admitted into the capture,
  whether or not a pending Windows read has completed (its completion is
  physical cleanup). A stream without EOF records
  `CaptureLoss::NoEofBeforeDrainDeadline`: an observation, not a cause (a
  process outside containment holding the pipe, a back-pressured reader and
  slow teardown look the same). Bytes already read are still queued;
  unread pipe contents are lost under the same entry.
- **Capture frozen** when, per stream, the reader has stopped and either the
  worker has written and closed everything queued, or the **sink finalisation
  deadline** passed. With `io.output` the output-file
  stream (§5.6) is one of the streams: frozen when it has an outcome, or
  `NotCollected{Timeout}` at the same deadline. A worker still blocked then records
  `CaptureLoss::WriteStalled`; `stored` is the snapshot of bytes it had
  confirmed written; the file is never used for comparison or reported
  complete; worker, file, lease and storage reservation are transferred and
  released only when the worker returns.
- **Transferred runs**: the cleanup service finalizes the logical
  record at the earlier of "all facts known" and **transfer + drain
  deadline**. Facts still unknown then are recorded as: status `Unknown`,
  cleanup `Unverified{RootNotObserved}` (or the actual reason), capture frozen
  with the losses observed so far. This cutoff **overrides** the sink
  finalisation deadline: any sink with an unfinished operation (queued bytes,
  write, flush or close in progress) records `WriteStalled`, is incomplete,
  is never compared, and keeps its resources until the worker returns.
  Physical cleanup continues; `cleanup.log` remains the initial summary
  (§6.2). A job waits for its runs' logical records, never for resources released.

### 5.3 Capture record

```rust
pub struct StreamCapture {
    pub observed: u64,            // bytes read from the pipe
    pub stored: u64,              // bytes confirmed written to the sink at capture freeze
    pub forwarded: u64,           // bytes written to the console (raw mode)
    pub eof: bool,
    pub exceeded_at: Option<u64>, // observed offset where the budget was first exceeded
    pub losses: Vec<CaptureLoss>, // ≤ 8, deduplicated by kind: BudgetDiscard | WriteError | WriteStalled
                                  // | NoEofBeforeDrainDeadline | PipeRead | ForwardIncomplete
    pub sink: Option<PathBuf>,
}
```

`complete = eof && losses.is_empty() && exceeded_at.is_none()`. For
`Sink::Discard` without a budget breach, discarding is intentional and
records no loss.

### 5.4 Retention reservations

Invariant, **per job**, kept atomically by the storage accounting interface
(the workspace budget is a soft pruning target defined in the storage
contract §6, not a reservation ceiling):

`retained bytes + reserved possible future writes ≤ budget`

- Before admission the job reserves the sum of `budget` over streams with a
  `File` sink (exact, since admission clips at the budget) plus a fixed
  **metadata reservation** of 1 MiB for the persisted spec (≤ 256 KiB),
  record (≤ 64 KiB), `cleanup.log` (≤ 64 KiB) and their temporary
  publication files; held until the persistence thread has returned from the
  last write. Checked arithmetic. Failure →
  `NotStarted{RetentionBudget}`, nothing stays reserved, the job admits no
  further runs. Before its first run the job also reserves the report bound
  of report contract §3.7 for `report.json` and its temporary file.
- **Report reservation**: exactly 2 × the report bound
  of the plan (report contract §3.7), in one reservation before the first
  run, held until report publication settles; never shared with another
  reservation and never taken lazily, so final-report headroom cannot be
  consumed by runs.
- **Judge staging and extraction**: each staged copy
  of §2.1 (the follow-up checker's `output` from the extracted `tout`
  included) and each extracted report or `tout` (§2.1, ≤ 64 KiB and
  ≤ 64 MiB) reserves its exact size before it is created; the bytes become
  retained at creation and are released when the judge-scratch removal is
  confirmed (extracted reports are never removed).
- **Transcripts**: at pair admission a relay-mode
  session reserves, per direction, 1 MiB of raw bytes plus 65 601 index
  records (65 536 records, 64 gap markers, the final record) of at most
  512 bytes each (format 2, error text included): 34 636 288 B per
  direction plus 1 024 B meta.json per session, **69 273 600 B** per session.
  A playback job (§9b.2) reserves the same amount for its new format-2
  transcript before admitting S. Refusal is `NotStarted{RetentionBudget}`
  like any admission reservation. At the session's resources-released
  milestone, or the replayed root's for playback, it is converted like a stream
  reservation. A persistent session (§9a.1) reserves the same bound for every
  case, including the first, during preparation before admission. Refusal is
  `NotStarted{RetentionBudget}`. After that case's writer joins, settle its
  reservation to measured retained bytes. At the next interactor's reconciled
  start commit, the preceding case's verdict becomes final. If it is `passed`,
  start removing its transcript and extracted `tout` in a background task under
  the workspace lease; the commit does not await disk I/O, and the driver's
  normal supervision and dialogue transport continue immediately. Until that
  commit, including preparation and creation waits, keep the preceding trace
  charged and present. Confirm deletion before releasing measured retained
  bytes: `retained + reserved ≤ budget` always holds, and pending removal never
  supplies speculative headroom. While case k+1 runs, at most one passed
  predecessor's measured trace (case k's) remains retained with removal in
  flight. Join that removal before preparing another successor, so earlier
  successfully removed passed traces are gone. Beyond ordinary run/scratch
  charges, a session needs headroom for one live reservation plus one measured
  trace, not all passed traces; a measurement or removal failure keeps its
  charge and the existing `JudgeScratch{TranscriptKept}` warning. Keep the
  cleanup result for report assembly without retrying or reordering warnings;
  `tout` follows its existing independent measured-removal rules. Join all
  background removal tasks before job end, including cancellation,
  infrastructure failure and early session termination, while retaining the
  job owner and workspace lease. The last case and all cases not `passed`
  retain session-end handling. Direct mode writes no transcript and reserves
  nothing for it.
- **File-based I/O** (§5.6): at a solution run's
  admission, together with its stream reservations, the job reserves the
  exact size of the frozen input when `io.input` is declared (the staged
  copy) and the run's stdout budget when `io.output` is declared (the
  extracted output file, `<run>/out/output`). Refusal is
  `NotStarted{RetentionBudget}` like any admission reservation, so a
  collection never fails for budget. The staged input's charge follows
  §5.6 (kept until its removal is confirmed, the program removed it, or
  the job's owner is released); the output reservation is converted at
  the run's resources released (the extracted length retained, the rest
  returned; for a transferred output-file worker, when it returns,
  §§3.3, 5.6). A checker's `output` copy of the extracted file is
  judge staging (above).
- At **resources released** the reservation is converted: bytes actually on
  disk become retained, the rest is returned. A stalled writer keeps its full
  stream reservation until it returns (a directory lease alone does not
  preserve headroom).
- **Release after removal.** For an iteration run (§1)
  the conversion above still happens at resources released. When the
  stress job then removes the iteration's scratch (stress contract §6.3
  R10) and the no-follow walker (storage contract §2) confirms the whole
  removal, the job releases exactly the retained bytes it committed for
  the removed files, through the storage accounting interface (storage
  contract §6.4); a partial or failed removal releases nothing and stops
  the job (stress contract §6.4). Bytes of files moved into a saved-failure
  staging directory stay retained until its publication commits, then are
  released (stress contract §7.5). Retained bytes are never released for a
  file that still exists in the job directory.
- Budgets count **logical file lengths**, not allocated blocks.
- Other tool-owned retained classes (copied test inputs and answers, build
  artifacts, job reports) are governed by the storage contract; storage MUST
  reserve them through the same interface before creating them.
- Files a program writes itself are outside any quota guarantee.
  The collected output file is no exception to this:
  its bound (§5.6) limits what cpf reads and retains, not what the program
  writes to disk.

### 5.5 Default budgets and deadlines

| Item | Default |
|---|---|
| Run stdout | 64 MiB, `Kill` |
| Run stderr | 1 MiB, `Discard` |
| Build / command / hook stdout and stderr | 1 MiB each, `Discard` |
| Raw `cpf run` | 64 MiB per stream, `Kill` (stdout), `Discard` (stderr) |
| Wall deadline when none configured | build 60 s, run 10 s, command 60 s, hook 30 s; submit 60 s |
| Submit stage stdout and stderr | 1 MiB each, `Discard` (as a build) |
| Version probe | stdout 64 KiB `Kill`, stderr 64 KiB `Discard`, wall deadline 10 s (*fixed*) |
| Deadline grace (§6.3) | 50 ms (*fixed*) |
| Reap deadline, from kill request (or from root exit observed when no kill preceded it, i.e. the post-exit containment kill) | 2 s (*fixed*) |
| Cleanup verification deadline, from root exit observed | 1 s (*fixed*) |
| Drain deadline, from drain milestone | 500 ms (*fixed*) |
| Sink finalisation deadline, from drain milestone | 5 s (*fixed*) |
| Post-run cwd measurement and clearing, including worker admission, from the start of the step; cancellation stops waiting | 5 s (*fixed*) |
| Retirement deadline, from the last record of an iteration finalized: every run of the iteration at resources released (stress contract §6.3 R6) | 5 s (*fixed*) |
| Persistence deadline, from the enqueue call (records: from record finalized; §6.2) | 5 s (*fixed*) |
| Persistence queue credits Q (§6.2) | 2 MiB; charge 8 KiB + encoded length (record: 64 KiB bound) (*fixed*) |
| Persistence credit wait limit, from the enqueue call | 1 s (*fixed*) |
| Persistence credit budget B per job | 10 s + 4 ms × 3 × planned executions (*fixed* formula); a stress job counts 6 + 10 × (21 + A) + A, with A = configured shrink attempt cap when enabled, else 0; transcript playback uses its ordinary potential plan |
| Human stderr final-drain deadline, from the final-batch enqueue instant t_q (not from delivery; rendering and lock acquisition before t_q are not covered); absolute, covers every write call, partial write and retry (report contract §8) | 5 s (*fixed*) |
| Console flush deadline (raw mode), from drain milestone | 2 s (*fixed*) |
| Raw final-diagnostic wait (raw mode), from the enqueue instant of the summary line; separate from the console flush deadline (report contract §8) | 2 s (*fixed*) |
| Event transport | 8 MiB total incl. backing buffers and terminal slot; `OutputChunk` ≤ 4 KiB (§9) |
| Retained tool data | 1 GiB per job, 4 GiB per workspace `runs/` (storage contract enforces) |

### 5.6 File-based I/O

A batch problem may declare `io = { input?, output? }` (configuration
contract §6.2). The rules below apply to the **solution run of each test
of `cpf test`** on such a problem and to nothing else (builds, judges,
raw `cpf run`, `cpf cmd` and hooks ignore `io`). The configuration
guarantees that the run's `cwd` is its own fresh `cwd/` (storage contract
§7; a shared `cwd` is refused) and that the problem is not interactive.
Windows refuses every job command before admission (report contract
§5.2), so these rules run on Linux and macOS only.

**Design.** File-based I/O adds no lifecycle of its own. Staging the
input is a preparation step of the run's creation thread (§3.4), with its
cancellation and ownership rules; collecting the output is one more
**capture stream** of the run, handled by a credited **output-file
worker** with the sink workers' admission, finalisation-deadline and
transfer rules (§§3.3, 5.1–5.2); removing the I/O scratch is part of the
existing post-run `cwd/` measurement step (storage contract §6.4). Reason:
each step has an owner and a bound. Post-run measurement and clearing use
one credited per-run worker and one fixed 5 s deadline from the start of
that step (storage contract §6.4), with cancellation able to stop waiting.
Timeout, I/O failure or cancellation produces a diagnostic
`cwd_unmeasured{reason: timeout|io|cancelled}`; no verdict is changed.
A still-running worker transfers to cleanup, retaining its credit, lease
and any retained-byte accounting until it returns. The cleanup poller
performs no filesystem work. Using a separate credited worker keeps later
runs' preparation available on the job's FIFO creation thread.

**Spec.** The job puts the declaration into the run's
`ResolvedExecutionSpec` (§2), so the supervisor reads no configuration:
`stage_input: Option<StagedInput { name: OsString, source: PathBuf }>`
(the frozen input) and `output_file: Option<OutputFileSpec { name:
OsString, budget: u64 }>` (`budget` = the stdout budget, *fixed* equal).
Both are part of `spec_digest` and `spec.json`.

**Directory handle H.** One descriptor per run with `io`, opened on
`cwd/` without following links (`O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`)
by the creation thread during preparation (after admission, before
staging and before process creation, §3.4). Staging, collection and the
scratch unlinks work only relative to H (`openat`, `fstatat` with
`AT_SYMLINK_NOFOLLOW`, `unlinkat`, directory reads), never through a path
string, so they always address the directory the program was started in,
even if the program renames or replaces `cwd/`. Owner and lifetime, one
owner at a time:

1. the **creation thread**, from opening until preparation ends. If the
   process is not created it removes the staged file and closes H itself
   before reporting the outcome; if its creation is abandoned (§3.4,
   staging handoff below) H stays with it and is closed when it returns;
2. at process creation H passes to the run's **output-file worker** when
   `io.output` is declared, otherwise directly to the **job**, with the
   run's other post-run state;
3. the output-file worker hands H to the **job** together with the
   output-file outcome when the stream freezes normally; when the worker
   is **transferred** (below) H goes with it, the worker closes H before
   reporting to the cleanup service, and the job never receives it;
4. the **job** uses H in the post-run `cwd/` step (below) and closes it at
   the end of that step; when the step is skipped it closes H at once.

H is part of the run's descriptor accounting: at most one per admitted
run (so at most 4 at a time, §3.3) plus one per abandoned creation (at
most one per job, §3.4); it is counted by the §10.2 leak checks, which
require no H outstanding at a quiescence point.

**Staging the input** (`io.input`), a preparation step of the creation
thread (§3.4: "staging for cwd"). It creates `cwd/<input>` exclusively
(`O_CREAT | O_EXCL | O_NOFOLLOW`, mode `0644` before the umask) and
fills it by reflink or byte copy from the test's frozen input
(`inputs/<test-id>.in`, storage contract §7), with the exact size
reserved at admission (§5.4). The copy is the program's to use: it may
read, modify, rename or delete it; the frozen copy and the
`input_sha256` of the report are unaffected, and each later run (another
test, a later job) gets a fresh copy. Outcomes follow §3.4 unchanged: an
I/O error makes the run `NotStarted{Setup}` (infrastructure); cancellation
is observed at the step boundaries before and after staging
(`NotStarted{CancelledBeforeStart}`). **Handoff:** the creation thread
owns the staged file, its writer and its charge until preparation ends.
If preparation ends without process creation, the creation thread removes
the partial or complete staged file itself before it reports the
outcome. If cancellation returns while a staging write is blocked (§3.4:
cancellation never waits for the creation thread), the run's outcome is
published without it, the staged file and its charge stay with that
creation thread, and they are settled only when it returns (it then
removes the file) or when the job's owner is released; nothing else
touches the file meanwhile. When the process is created, the staged file
becomes I/O scratch of the run (below).

**stdin.** With `io.input` the run's stdin is `StdinSource::Null`. Without
it (only `io.output`) stdin is the frozen input file as for every batch
run. Reason for null rather than the same bytes: the declaration says
where the program reads, and a judge that offers only the file gives the
program an empty or closed stdin; a program that still reads stdin then
reads end-of-file at once and fails visibly (a wrong or missing output),
never passes locally by reading the stream the judge will not provide,
and never blocks. A judge that offers both is modelled by declaring
`output` alone.

**stdout.** With `io.output` stdout keeps its policy and budget (§5.5,
configuration contract `stdout_cap`): it is captured to `out/stdout` as
evidence, and a `Kill` breach still stops the program, but it is **not a
consumed stream** (report contract §2.2): it is never compared, never
staged for a checker, and a `Discard` breach on it is a note. Its
infrastructure losses (`WriteError`, `WriteStalled`, `PipeRead`,
`NoEofBeforeDrainDeadline`) stay infrastructure (report contract §2.2 row
1), unchanged. With `io.input` alone stdout is the judged output as
usual.

**Collecting the output** (`io.output`): the **output-file stream**.
The run has one more capture worker, the **output-file worker**, credited
and created at admission like a sink worker (§3.3; admission failure
`NotStarted{CleanupCapacity}` or `NotStarted{Worker}` as for every
worker). It starts collecting when the run's cleanup has a result (so no
contained process remains to write; an `Unverified` cleanup is allowed,
as for stdout, §6.4: the collection snapshots the bytes once) and only
when the run started, its status is not `Unknown`, its cleanup is not
`Incomplete` and it was not stopped by cancellation (`stop_trigger ≠
Cancelled`); otherwise the stream is `NotAttempted`. A capture loss found
later still makes the run infrastructure (report contract §2.2), and the
collected file is then not judged. The collection is part of **capture freezing** (§5.2):
the capture is frozen only when the output-file stream has an outcome
too, and the record (§6.1 `output_file`) is finalized after it.
**Bound:** the stream shares the run's **sink finalisation deadline**
(5 s from the drain milestone, §5.5). A collection without an outcome at
that deadline is `NotCollected{Timeout}` (the analogue of `WriteStalled`:
never judged); the worker, the directory handle, the opened file, the
partial copy and the output reservation are **transferred** exactly as
for a stalled sink worker (§5.2): the worker finishes or fails its own
blocking operations, removes its partial copy itself, and then reports to
the cleanup service, whose poller only receives the completion and
releases the credit, the lease and the reservation (§3.3); the poller
never performs file operations. A copy the worker could not remove stays
charged until the job's owner is released. Cancellation intent does not
stop the collection (it is capture, not a check); whether its outcome is
judged is decided by the check's arbitration (report contract §2.4 step
3).

**Collection steps.** Each directory read lists at most **65 536**
entries through the handle (*fixed*; the program may keep adding
entries). An attempt (at most **3**, *fixed*):

1. **Pathname observation** (no open yet): `fstatat(cwd, <output>,
   AT_SYMLINK_NOFOLLOW)` gives a type and inode, or an error. When it is
   a regular file, `openat(cwd, <output>, O_RDONLY | O_NOFOLLOW |
   O_NONBLOCK | O_CLOEXEC)` and `fstat` on the handle follow; the handle
   counts only if it is regular with the same device and inode. A
   symbolic link, directory, FIFO, socket or device is **never opened**:
   a FIFO is never waited on, a socket never connected, a link never
   followed, wherever it points.
2. **Confirming listing L**, one bounded directory read made **after**
   step 1. It records the entry whose name is **byte-equal** to the
   declared name (UTF-8) with its inode number, whether an entry has the
   same storage contract §2.1 collision key (`OUT.TXT` for `out.txt`, an
   NFD spelling of an NFC name), and whether the read was cut off at the
   bound. A listing error: `EACCES` (the program removed its own
   permissions on `cwd/`) → `Unreadable`; any other → `NotCollected{Io}`.
3. **Decision.** Spelling first, for every outcome:
   - no byte-equal entry: cut off → `TooManyEntries`; a key-equal entry
     → `Misnamed`; neither → `Missing` (step 1's result is discarded, so
     a case-insensitive lookup of another spelling never decides);
   - a byte-equal entry whose inode equals step 1's: by step 1's type, a
     link → `NotRegular{Link}`, a directory → `NotRegular{Directory}`, a
     FIFO, socket or device → `NotRegular{Other}`; a regular file with a
     handle → **accepted**; a regular file whose open failed with
     `EACCES` or `EPERM` → `Unreadable` (the program's own file in its
     own directory, like a judge's report);
   - a byte-equal entry and step 1 failed with `EACCES` (no search
     permission on `cwd/`, a directory-level condition independent of
     spelling) → `Unreadable`;
   - a byte-equal entry and step 1 failed with `ENOENT`, `ELOOP` or
     `ENXIO`, or its inode differs (a rename or replacement between the
     two observations) → next attempt;
   - any other error in step 1 → `NotCollected{Io}`.

   Guarantee: **every outcome except `Missing`, `Misnamed` and
   `TooManyEntries` rests on a directory read, made after the pathname
   observation, that listed the observed inode under the exact declared
   spelling**; the other three rest on that read not listing the exact
   spelling. A case- or normalisation-insensitive filesystem (APFS)
   therefore gives the outcome a case-sensitive one gives, also for links,
   directories and unreadable files spelled differently. After 3 attempts
   without a decision → `NotCollected{Unstable}` (a surviving descendant
   kept renaming or replacing the file, or the filesystem lists inode
   numbers inconsistent with `st_ino`). Everything after acceptance reads
   the accepted handle: a later rename, or a new file put at the name,
   changes nothing; a write to the same inode before the copy ends is part
   of the snapshot.
4. **Size.** With `b` the budget, a `st_size` above `b` on the accepted
   handle → `TooLarge{size}` without reading. Otherwise the worker copies
   at most `b` bytes from the handle into the extracted copy (step 5);
   when exactly `b` bytes were copied it reads **one more byte into
   memory only** (never written): a byte → `TooLarge{size: b + 1}` (the
   file grew while read), and the partial copy is removed. The copy on
   disk never exceeds the `b` bytes reserved. A file shorter than
   `st_size` at the time of the read is collected with the bytes read. An
   empty file is collected with 0 bytes: it is an output, unlike a
   missing file.
5. **Extraction.** The bytes are written to `<run>/out/output` (a
   tool-created file outside `cwd/`, created exclusively, flushed and
   closed, not fsynced) and hashed (SHA-256) while written →
   `Collected{bytes, sha256}`; the copy's bytes become retained and the
   rest of the reservation is returned when the run's resources are
   released (§5.4). A read error on the accepted handle, or a create,
   write or close error on the copy → `NotCollected{Io(errno)}`; the
   partial copy is removed by the worker (a failed removal: `io_scratch`
   warning `partial_copy_kept`, the bytes stay charged until the job's
   owner is released).

There is **no truncated comparison**: a `TooLarge` file is never
extracted or judged, as a stdout `Kill` breach stops the program and a
budget breach on a consumed stream is an output-budget outcome. The read
bound is the cap of the stream it replaces; the program's own write is
not limited (§5.4 last bullet; design §6.2): a program can fill the disk
through its output file as through any file, before `cwd_bytes` clears
`cwd/` after the run. No write-time limit (`RLIMIT_FSIZE`) is installed:
it would apply to every file the program writes and turn the breach into
a signal.

Outcomes, as recorded (`RunRecord.output_file`, §6.1; report contract
§4.6 `output_file`):

| Outcome | Whose | Judged as (report contract §2.15) |
|---|---|---|
| `Collected{bytes, sha256}` | – | the output O of the comparator or the checker's `output` |
| `Missing`, `Misnamed`, `NotRegular{Link \| Directory \| Other}`, `Unreadable`, `TooManyEntries` | the program | no output: `wrong_answer` after an otherwise successful run |
| `TooLarge{size}` | the program | output budget, stream `output_file` |
| `NotCollected{Io(errno) \| Timeout \| Unstable}` | cpf (or an unobservable survivor) | check error: `infrastructure` after an otherwise successful run |
| `NotAttempted` | – | none (the run's class decides) |

**I/O scratch and `cwd/` measurement.** After the record is finalized,
the job's existing post-run `cwd/` step (storage contract §6.4: measure,
and beyond `cwd_bytes` clear with `CwdOverflow`) runs with three
additions and no other change to its thread or bounds: (a) before
measuring it unlinks through H, without following links, the staged
input (`cwd/<input>` when that name
is a regular file or a link; a directory or nothing at the name is left
alone) and, after a `Collected` outcome, the original `cwd/<output>` (the
extracted copy is the evidence); (b) the path-based measurement and
clearing run only if `cwd/` in the run directory is still the directory
H names (same device and inode by `fstatat(AT_SYMLINK_NOFOLLOW)` and
`fstat(H)`); otherwise (the program renamed or replaced `cwd/`) they are
skipped with an `io_scratch` warning `not_measured` and both directories
are left to pruning; (c) H is closed at the end of the step. Because the
record is finalized only
after the output-file stream has an outcome, a clearing of `cwd/` never
turns a valid output file into `Missing`. When the output-file worker was
**transferred**, the step is skipped for that run (it would race the
worker on the same directory): no measurement, no clearing, no
`CwdOverflow`, an `io_scratch` warning `not_measured`; the directory is
left to pruning. The staged input is tool-created and never counts
towards `cwd_bytes`; whatever the program wrote, a renamed staged copy
included, counts. A failed removal is an `io_scratch` warning
(`staged_input_kept`, `output_kept`) that never changes a verdict; the
staged input's recorded size is then excluded from the measurement. The
step's own duration and its behaviour on a stalled filesystem are those
of the existing measurement (storage contract §6.4), which file-based
I/O does not change.

**Staged-input charge.** The staged input stays charged to the job (§5.4)
until cpf's removal of it is confirmed, or until the `cwd/` step finds
that the name no longer holds a regular file (the program removed,
renamed or replaced the copy; from then on those bytes are program
output, outside the quota, §5.4 last bullet), or, when neither happens
(a failed removal, a skipped step, an abandoned creation), until the
job's owner is released (storage contract §6.4). Repeated failures can
therefore refuse later admissions but never exceed `job_bytes`.

### 5.7 Submitted output capture

An output-only test has no solution execution. After resolving the
injective mapping (C §9.4), cpf captures selected outputs before any judge
build or run. Every open is nonblocking, no-follow, relative to the verified
problem directory; each component and the opened handle are checked.
Existing links, directories and special files are configuration refusals
(7) before capture, not missing files. A substitution during capture is
infrastructure, never followed. Existing same-file aliases are refused (7).
Capture uses exclusive destinations `inputs/outputs/<test-id>.out` and
streaming reservations in the job budget; no allocation/read trusts stat
size, and a changing file cannot bypass the cap by growing after stat.

Read in chunks of at most 64 KiB, at most cap + 1 bytes per selected
file; the cap never sizes an in-memory allocation. Exactly cap bytes is allowed;
an additional byte yields `too_large` and discards the partial copy. EOF
within the bound gives a frozen copy, bytes and SHA-256 of bytes actually
captured. `ENOENT` at open (including absent ancestor) is `missing`.
Permission errors, other open/read/stat/write errors, reservation failure,
timeout and unstable identity are infrastructure. They never turn into WA.
Stat changes during a successful copy do not claim a simultaneous snapshot;
the copy is the judged byte string, as S §7. A missing or too-large result
is a completed capture observation; other tests can still be judged.

Capture I/O failure is retained as a per-test `io_error` observation and
the job becomes ready with infrastructure evidence; it closes admission
for that and later test stages. This is an explicit exception to S §7's
whole-job refusal for source/input capture failure: failure to freeze test
input/answer or judge sources still refuses before ready (8). Infrastructure
captures are not fingerprintable. A file exceeding its per-file bound is
`output_rejected{output_too_large}`, not a fabricated solution OLE.

Each test then validates its input if declared. After validator success,
missing output gives `wrong_answer{missing_output}` with zero credit;
too large gives verdict `output_rejected` with zero credit. Neither starts
a checker, even without a reference answer. A valid captured output is
compared or staged as the checker's `output` by §2.1. Judges still build
and run normally and have ordinary report entries; validator/judge failures
never become output rejection or wrong answer. The output-only report
reduction is report §2.16.

## 6. Outcome model

### 6.1 Types

```rust
pub enum Execution {
    NotStarted { reason: NotStarted },  // CancelledBeforeStart, CreateFailed{api, raw_error}, Limit(errno),
                                        // UnsupportedLimit, Unsupported, ContainmentUnavailable, Setup(io),
                                        // CleanupCapacity, Worker, RetentionBudget, SpecTooLarge
    Started(Started),
    Transferred,                         // cancelled during committed creation; child existence unknown
}
pub struct Started {
    pub status: Termination,
    pub stop_trigger: Option<StopTrigger>,   // what made the supervisor kill, if it did
    pub enforced_at: Option<Duration>,       // deadline enforcement committed (§6.3)
    pub termination: TerminationEvidence,
    pub cleanup: Cleanup,                    // §4.4
    pub violations: Vec<Violation>,          // WallDeadline, OutputBudget{stream, offset}
    pub timing: Timing,
}
pub struct TerminationEvidence {             // ≤ 8 attempts
    pub attempts: Vec<KillAttempt>,          // { at: Duration, method: KillMethod, result: Result<(), i32> }
}
pub enum Termination {
    Exited { code: i64 },                    // Windows raw u32; NTSTATUS name attached when known
    Signalled { signal: i32, core_dumped: bool },
    Unknown,                                 // ReapTimeout / reap failure
}
pub enum StopTrigger { WallDeadline, OutputBudget(Stream), MemorySampleLimit { bytes: u64 }, Cancelled }
pub struct Timing {
    pub setup: Duration,                     // §3.4
    pub wall: Option<Duration>,              // §6.3, monotonic, all OSes
    pub observer: Observer,                  // Pidfd | Kqueue | Polling | ProcessHandle
}
pub struct SpecRef { pub digest: [u8; 32], pub persisted: Option<RunPath> }
pub struct RunRecord {
    pub spec: SpecRef,
    pub execution: Execution,
    pub stdout: StreamCapture,
    pub stderr: StreamCapture,
    pub output_file: Option<OutputFileCapture>, // §5.6 outcome; None without io.output
    pub measurements: Vec<Measurement>,
    pub cpu_limit: Option<CpuLimitEvidence>, // §7.2; frozen waited-exit evidence, no stop
    pub limits: Vec<InstalledLimit>,         // §7.2
    pub supervisor_errors: Vec<SupervisorError>, // ≤ 16, deduplicated: Register, Wait, PipeRead, Kill,
                                                 // Reap, ReapTimeout, Accounting, Worker
    pub notes: Vec<Note>,                    // ≤ 16: ObserverFallback, DeadlineGrace, LimitLowered, …
}
```

Every vector in a record is capped and deduplicated, every path field is
≤ 4 KiB serialised (paths are tool-chosen inside the run directory), so the
serialised record is ≤ 64 KiB by construction. A `NotStarted` record has
empty captures.

### 6.2 Milestones and publication

- The record is **finalized** once capture is frozen, cleanup has a result
  and status is known (or `Unknown`), or creation cancellation returns
  `Transferred` (§3.4). It never changes afterwards. `cleanup.log` is the
  bounded initial summary written by the job's persistence at record time;
  late events (a stalled writer returning, a late reap) after persistence
  settles are not appended. If the public future is dropped with no live
  engine to persist it, cleanup finalizes the outcome only in memory and
  publishes it through the ticket (§3.2); it owns no persistence queue.
- The verdict is **derived after** finalization from all fields, never from
  the stop trigger alone.
- Exactly one component finalizes each record: the supervisor, or the
  cleanup service for transferred resources. A §3.4 `Transferred` record is
  a finalized cancellation snapshot; the eventual ticket outcome is separate.
- **Persistence**: each artefact (spec, record, `cleanup.log`, report) is
  one temp file + rename (storage contract) on the job's single persistence
  thread, fed by one queue in enqueue order. Specs are enqueued at
  admission, before process creation; a record **immediately at
  finalization** (t_rec), followed by its first `cleanup.log`; the report at
  the start of report phase S (report contract §2.9). Size bounds: spec
  ≤ 256 KiB, record ≤ 64 KiB, `cleanup.log` ≤ 64 KiB (then a truncation
  marker), report ≤ the report bound of the plan (report contract §3.7:
  a fixed part plus per-execution and per-test parts; configuration
  contract §8.2 caps runs and judged tests per job).
- **Queue credits**: the queue holds at most **Q = 2 MiB** of credits
  (*fixed*). An artefact is charged 8 KiB (the cost of one write) plus its
  encoded length, known at enqueue for specs and `cleanup.log`, or, for a
  record, which the thread encodes, its 64 KiB bound. The largest charge,
  264 KiB, fits Q, and ≤ 256 artefacts are ever queued. The report takes no
  credits: one queue position is reserved for it at job start and never
  used by another artefact. A charge returns to the pool when the thread's
  write of that artefact returns, published or failed. Credits measure
  in-memory queue capacity only and are distinct from the §5.4 metadata
  reservation, which stands for possible disk bytes; credits never create
  disk headroom and reservations never enter the credit pool. Credit
  release happens at every write return and never waits for reservation
  settlement. Once the thread is unavailable the pool is closed: credits
  returned after that, and those of artefacts it will never write, are not
  reissued.
- **Reservation settlement**, exactly one owner per write (storage
  contract §6.4 commit):
  - *Normal completion*: the write returns before its deadline and before
    the thread is marked unavailable. The persistence thread itself
    commits that artefact's measured disk bytes to retained bytes and
    releases the rest of its reservation at the return, then reports the
    result.
  - *Late completion*: the write returns at or after its deadline, or
    after the thread was marked unavailable. The thread commits nothing
    and reports no publication; it moves the reservation with the measured
    bytes into its return value and exits. Whoever joins the finished
    thread commits them once when it drops that value: the job's
    persistence service if the thread has already finished when the job
    drops it, otherwise the cleanup service after the handover (below).
    Queued artefacts never written release their reservations at the same
    point, uncommitted.

  The thread decides normal or late once, at the return, against its
  deadline and the unavailability flag, so no write is committed twice or
  left uncommitted.
- **Enqueue** takes the charge in call order (no overtaking). When credits
  are short the calling task waits, never blocking a thread and never
  holding the verdict lock, until the first of:
  - credits granted: the artefact is **accepted**;
  - the **credit wait limit**, 1 s after the call: `QueueFull`;
  - the **credit budget** B exhausted: the wall time during which at least
    one enqueue of the job waits reaches B = 10 s + 4 ms × 3 × planned
    executions, fixed at admission (≤ 130 s): `QueueFull`;
  - cancellation intent (§6.4): `Cancelled`;
  - the thread becomes unavailable (a missed deadline, below, or the
    thread has exited): `WorkerUnavailable`.

  A `QueueFull` from either limit makes the queue **nonblocking** for the
  rest of the job: every current wait ends with `QueueFull`, and a later
  enqueue that finds credits short fails at once with `QueueFull`. After
  cancellation intent a later enqueue that finds credits short fails at once
  with `Cancelled`; one that finds credits is accepted, so evidence of
  cancelled runs is persisted whenever it fits. With the thread unavailable
  an enqueue fails at once with `WorkerUnavailable`. A refusal is the
  artefact's settled result and changes only its reference and `persist`
  warning, never the execution's evidence, result or course. The job's
  total credit waiting is ≤ B; with a stalled thread it is ≤ 1 s, because
  the first limit expiry makes the queue nonblocking.
- **Iteration runs** (§1) are an exception to "specs are
  enqueued at admission": an iteration run's spec is encoded and its size
  checked at admission (§2), and held in memory with the live iteration.
  At the iteration's retirement (stress contract §6.3), a **saved** or
  **kept** iteration enqueues, for each of its runs, the spec, the record
  and the first `cleanup.log` (≤ 30 artefacts); a passing or counted-only
  iteration enqueues nothing. Each such artefact's publication deadline is
  its own enqueue **call** at retirement + 5 s, records included (the
  `t_rec + 5 s` rule applies to records enqueued at finalization only).
  The iteration's artefacts **settle** (each
  has a result, by the rules below) before the next iteration is admitted,
  so at most one iteration's artefacts are ever queued. All other rules
  of this section apply unchanged (charges, waits, B, deadlines,
  settlement owners). The job's final settlement (report contract §2.9 W)
  then covers only the builds' artefacts and the last retired iteration's,
  already settled. For B, "planned executions" of a stress job uses the bounded §5.5 formula.
- **Correctness** is the state machine above and below with its *fixed*
  values (Q, the charge, the 1 s limit, B, the 5 s deadlines), for any
  write service times. It is tested with a controlled writer and a
  controlled clock (report contract §9: scripted service times, an
  injected monotonic clock), never with an assumed filesystem rate.
- **Design point** (sizing rationale, not a guarantee). Service
  assumption: while any artefact is queued, the persistence thread hands
  back the credits of one artefact at least every 4 ms. Those 4 ms cover
  the whole per-artefact cycle: encoding (records), the write and its
  syncs, reservation settlement, result publication, credit release, and
  any scheduling gap or lock wait before the next write starts. Under that
  assumption no `QueueFull` and no `Timeout` occur. An enqueue waits only
  while credits are short, so work is pending throughout every wait and
  credits come back at least every 4 ms: total waiting ≤ 3 × planned
  executions × 4 ms < B. Enqueues are served in call order and ≤ 5
  producers enqueue concurrently (4 admitted runs and admission, §3.3), so
  a wait ends once ≤ 5 × 264 KiB has been freed in charges of ≥ 8 KiB,
  ≤ 165 cycles (660 ms) < 1 s. An accepted artefact waits ≤ 1 s for
  credits and then behind ≤ 256 queued artefacts (≈ 1 s), inside its 5 s.
  A bound on write calls alone is not enough: one slow cycle (a 1.2 s
  write, or a 1.2 s pause between writes, while the queue is full) ends
  waits with `QueueFull`, and aggregate throughput does not prevent it.
  Real hosts give no such bound, so there the outcomes are those the state
  machine yields from the actual service: backpressure (≤ B in total),
  then `QueueFull`, or `Timeout` and `WorkerUnavailable`. A successful
  real-filesystem run (report contract §9.2) shows only that that run
  published everything, not that the host meets the service assumption.
- **Publication deadline**: each accepted artefact's deadline is its
  enqueue **call** + 5 s, the credit wait included (for records t_rec + 5 s,
  matching §5.5 and §10.1); the report's is its enqueue at the start of S
  + 5 s. A refused artefact has no deadline. When an artefact misses its
  deadline the job records `PersistError{artefact, Timeout | Io(err)}`,
  marks the persistence thread **unavailable**, fails every still-pending
  artefact of that job at once with `PersistError{Timeout}` and ends every
  current credit wait with `WorkerUnavailable`. Later artefacts fail with
  `PersistError{WorkerUnavailable}` (no replacement thread); the job still
  finishes and prints its in-memory report with `--json`; the deadline does
  not cancel the syscall. The job never names a path it has not seen
  published (in `JobFinished`, the report or a record). A late rename may
  still land (late completion, above); it is harmless and is not appended
  to `cleanup.log` (above):
  it follows a missed deadline, after which the job's queue is unavailable,
  and the cleanup service owns no persistence path. When the job drops its
  persistence service while the thread is unavailable or still owes a
  result, the thread passes to the cleanup service with its thread credit,
  its job-owner clone (lease and byte budget) and the metadata reservations
  of its current and queued artefacts, without a cleanup slot. The service
  never waits for it: each poll joins the thread only once it has finished
  (as for transferred sink workers), then settles the late write as above
  (the one commit of its measured bytes) and releases the rest. A healthy idle thread is not transferred;
  closing its queue ends it, and it returns its own credit. The in-memory
  report stays authoritative for the invocation.
- **Settlement**: a job settles its persistence before finalizing its
  report: it waits, outside the verdict lock, until every artefact it
  enqueued (specs, records, first `cleanup.log` publications) has a result,
  published or `PersistError`. A refused artefact settles at its refusal and
  an accepted one by its deadline. Every enqueue call has returned when
  settlement begins, so it ends at once with no accepted artefact (e.g. a
  build-free `build`) and otherwise by the last accepted enqueue call
  + 5 s, at most 5 s after it begins; it leaves the thread idle or
  unavailable: the report never queues behind another artefact, and with
  the thread unavailable it fails at once. Cancellation ends credit waits but no deadline. The report
  then names a path for every published artefact and an error for every
  other (report contract §2.9 W); the bound to `JobFinished` is report
  contract §2.9 S.

### 6.3 Deadline semantics

The wall deadline is an **observation-based deadline with a fixed 50 ms
grace** on one monotonic clock on every OS.

- `t_created` = monotonic instant when creation returned. The timer fires at
  `t_created + wall_deadline` and is only the enforcement trigger.
- **Measured wall** = monotonic instant the exit was observed − `t_created`,
  on all OSes. Windows `GetProcessTimes` lifetime is kept only as a separate
  measurement (`ProcessLifetime`, §7.1), never used for the verdict.
- **Enforcement:** when the timer is ready, the supervisor does one exit
  check (§4). Exit observed → it is an exit. Otherwise submit wall to the
  trigger arbitration below. If wall is selected and no earlier trigger
  was committed, **commit enforcement** (`enforced_at`,
  `stop_trigger = WallDeadline`) before requesting the kill. A timer ready
  after another stop never replaces that trigger. The same exit check runs
  whenever exit and timer are ready in one wakeup, so polling order never
  decides.
- **Violation** iff enforcement was committed before exit was observed, or
  measured wall > `wall_deadline + 50 ms`. An exit observed after the commit
  does not revoke it (whether the kill caused that exit is not knowable).
  Measured wall in (`wall_deadline`, `wall_deadline + 50 ms`] without a
  commit → no violation, `Note::DeadlineGrace`.
- Narrowing, stated in the docs: a supervisor stall longer than the grace
  (heavy load, suspended `cpf`) or polling observation (≤ 10 ms, §4.1) can
  produce a violation for a program that finished in time; `Timing.observer`
  records how exit was observed. The grace is a policy tolerance, not a bound
  on observation error, and gives no running program extra time.
- Cancellation observed after the root exited does not change the run; it
  affects the job (§6.4).

**Trigger arbitration.** Use the single total order in checkers design
§6.1 (same-wakeup order and its trigger mapping), restricted to the run's
applicable triggers. It covers cancellation, wall, output budget, sampled
memory and every interactive trigger; no separate polling-order priority
exists here. Before selecting a live stop, do the non-blocking exit check:
an available exit is recorded first and drops a pending sample trigger.
For a still-live role, a due wall deadline participates even if its timer
callback has not run. Preserve all independently observed wall and output
violations, but commit only the first selected trigger, before signalling.

**First committed trigger wins**, including when a sampled stop commits
and measured wall is later reconciled: a later wall violation remains
diagnostic and cannot replace that memory stop's class or session verdict.
The same rule applies to wall versus output budget and cancellation; a
wall/output/cancellation trigger already committed before a sample wins.
Later triggers are diagnostics, not replacement stops. Infrastructure is
always handled first. CPU evidence is also root-exit evidence, never a
stop trigger: an already committed wall/output/memory/cancellation stop
keeps its result. After observation of a qualifying natural CPU exit, an
uncommitted wall trigger and later wall reconciliation cannot replace that
exit. An earlier committed stop remains decisive. Such a measured wall
violation is retained as diagnostic evidence but is ineligible for class
selection. Without a committed stop, other eligible measured violations
retain their listed precedence under §6.4. Linux OOM counters are frozen
root-exit evidence (§4.1), never a supervisor stop trigger. Sessions reduce
only their closed facts (checkers design §6.2), without a run-summary postpass.

### 6.4 Test verdict and job cancellation

Precedence (supersedes the list in design §6.3):

`infrastructure` > `cancelled` > `wall deadline` >
`session limit` > `idle` > `output budget` > `memory limit` > `cpu time limit` > `signal` > `nonzero exit` >
`checker failure` > `wrong answer` > `presentation
error` > `unchecked` > `pass`, where a judged or interactive test is
derived by report contract §§2.11–2.12 and a job by §2.7 (a scored job
after every other row). This list does not override §6.3's wall eligibility
or first-committed trigger rules: an uncommitted wall trigger or later wall
reconciliation cannot replace a qualifying natural CPU exit; later
wall/output violations cannot replace an already committed sampled stop,
and earlier committed wall, output or cancellation wins over memory.
A session uses the earliest decisive closed-record fact
and its cancellation arbitration, rather than this batch precedence list.

- `infrastructure`: `NotStarted` other than `CancelledBeforeStart`, any
  `SupervisorError`, cleanup `Incomplete`, status `Unknown`, or any stdout
  loss of kind `WriteError`, `WriteStalled`, `PipeRead`,
  `NoEofBeforeDrainDeadline` or `ForwardIncomplete`. Each loss kind is judged
  on its own: a budget breach (`exceeded_at`, `BudgetDiscard`) gives the
  output-budget verdict and never excuses another loss. A `Discard` breach
  on a stream that is not compared is a note, not an output-budget outcome
  (report contract §2.2).
- `memory limit`: a committed `MemorySampleLimit`, or a
  memory-enabled run cgroup and the frozen root-observation read of leaf
  `memory.events.local` with both `oom > 0` and `oom_kill > 0`, subject to
  the committed-trigger rule above. Missing/failed counters never qualify.
  This is the user-selected evidence rule, not proof of kill causality.
  Other local-limit failures (including `RLIMIT_AS`) keep ordinary outcomes.
- `cpu time limit`: configured `RLIMIT_CPU` plus §7.2's frozen evidence;
  classify `cpu_time_limit` (exit 1 for solution/program failures). When
  memory and CPU evidence coexist without an earlier stop, memory wins.
  A judge CPU failure is `checker_failed{crashed, reason: cpu_time_limit}`;
  a build failure remains `build_failed`. Session evidence is in
  `RootExited`, never inferred by a run-summary postpass.
- Cleanup `Unverified` does not block a pass; the summary says "cleanup not
  verified".
- A pass requires `Exited{0}`, no violation, stdout complete, no supervisor
  error, cleanup `Confirmed` or `Unverified`, and a comparison that ran and
  matched. With `io.output` (§5.6) "stdout complete"
  is replaced by "no stdout infrastructure loss and the output file
  `Collected`", and the comparison runs over the collected file.
- Comparison after an unsuccessful execution is diagnostic only.
- **Cancellation arbitration**: cancellation records
  **intent** only (flag and time) and stops admission; it never writes a
  verdict. Each test's verdict is derived once, after its records are
  finalized, from execution evidence and the comparison result or
  `comparison skipped`, under one per-job verdict lock that cancellation also
  takes to set intent, so every derivation sees intent either before or
  after. Intent arbitrates check admission per report contract §2.4. A
  check I/O failure is infrastructure unless the check is diagnostic, in
  which case it is evidence only. A test is `cancelled` if its run was
  stopped by cancellation, never started (`CancelledBeforeStart`) or had its
  comparison skipped by cancellation — unless its evidence is
  infrastructure, which keeps precedence. Comparisons skipped after an
  unsuccessful execution publish through the same path. The job verdict
  follows the precedence of report contract §2.7 (`internal_error`, then
  `infrastructure`, then `cancelled`, then the outcome rows): it is
  `cancelled` only if no higher-precedence value applies and some primary
  execution or check was stopped, skipped or refused by cancellation;
  intent that stopped nothing leaves the completed verdict. Every intent
  set before report finalization is recorded with its phase (report
  contract §2.9) and the process status follows report contract §5.2. The
  report is still finalized.

## 7. Limits and measurements

### 7.1 Measurements

```rust
pub struct Measurement {
    pub kind: MetricKind,           // PeakMemory | PeakRss | PeakWorkingSet | PeakJobCommit | CpuTime | ProcessLifetime
    pub value: Option<u64>,
    pub unit: Unit,                 // Bytes | Microseconds
    pub scope: Scope,               // Root | RootAndWaitedDescendants | Job | Cgroup
    pub aggregation: Aggregation,   // MaxOfProcesses | Sum | JobPeak | CgroupPeak
    pub completeness: Completeness, // Final | Partial (see rules below)
    pub method: &'static str,
    pub reason: Option<String>,     // why None / Partial, ≤ 256 bytes
    pub sampling: Option<Sampling>, // macOS peak_memory only, report contract §4.5
}
```

| Metric | Linux | macOS | Windows |
|---|---|---|---|
| Peak memory | `memory.peak`, bytes, method `cgroup_memory_peak`, scope `cgroup`, aggregation `cgroup_peak` | root `ri_lifetime_max_phys_footprint`, bytes, method `rusage_lifetime_max_phys_footprint`, scope `root`, aggregation `max_of_processes` | unsupported |
| Peak RSS | `wait4` `ru_maxrss` ×1024; root and its waited-for descendants; max over processes (kernel high-water mark, not a simultaneous tree peak) | same, bytes; offered only if Unix accounting validates it, else declared unsupported | — |
| Peak working set | — | — | root process, `PeakWorkingSetSize` |
| Peak job commit | — | — | job, `PeakJobMemoryUsed`, `Final` only after `Confirmed` |
| CPU time | `ru_utime + ru_stime`, root + waited descendants, sum | same | job `TotalUserTime + TotalKernelTime`, sum |
| Process lifetime | — | — | root, `GetProcessTimes` exit − creation (informative only, §6.3) |

`peak_memory` is requested by default on Linux/macOS alongside existing
platform metrics (except the helper exemption in §4.1); `peak_rss` from
`wait4` remains separate. Cgroup scope includes all
processes placed in the run cgroup and its descendant cgroups, including
process-group escapees; `cgroup_peak` is the simultaneous charged peak,
not a maximum of per-process peaks. `Final` requires cleanup `Confirmed`
and a successful final read before leaf removal; otherwise `Partial` with
reason `cleanup_not_confirmed` when a peak was read. No delegation → null,
`Partial`, `not_delegated`; no `memory.peak` interface (including kernels
before 5.19) → null, `Partial`, `interface_unavailable`; other read failure →
null, `Partial`, `accounting_failed`. Optional cgroup setup fallback keeps
its §4.1 `reason` for the unavailable peak, including when optional memory
setup fails but a pids-enabled leaf remains in use. Never infer availability
from kernel version. Missing `memory.events.local` is unavailable OOM evidence,
not a memory-limit verdict; a failed read is diagnostic accounting failure, not
an added `SupervisorError` that would mask ordinary termination.

On macOS the primary memory number is root lifetime peak physical
footprint, excluding descendants. A successful validated zombie read is
`Final`, even if group cleanup is unverified (scope is the root only).
Otherwise use the maximum successful sampled **root** footprint, method
`sampled_phys_footprint`, scope `root`, aggregation `max_of_processes`,
`Partial`, reason `sampled`. No successful root sample → null, `Partial`,
`accounting_failed`. Retain sampling statistics even when the final read
succeeds: `Sampling { interval_us: 10000, samples: u64,
incomplete_samples: u64 }`. `samples` counts attempted group samples
(including incomplete and immediate first sample),
`0 <= incomplete_samples <= samples`; counters saturate at `u64::MAX`.
There is no sample list. `sampling = None` for all other measurements.
The resolved `measure` list has at most six kinds, deduplicated in first
occurrence order during preparation.
A `SampledMemory` limit requires `PeakMemory` in the resolved `measure`
list (insert it once during preparation if absent), so interval and
counters are always reported for sampled-limit runs. Its trigger records
the complete group sum separately from the root peak. Every
requested metric appears, including null/unavailable ones; null values and
all `Partial` measurements require a reason. Existing metrics retain their
existing completeness rules. CPU evidence always requests `CpuTime` (insert
it once if absent) and uses the exact `wait4` `ru_utime + ru_stime` sum for
the root and descendants that the root waited for; it excludes unwaited
live children. This accounting scope is broader than the kernel's per-process
`RLIMIT_CPU` enforcement. Convert to microseconds with checked widened
arithmetic; unavailable/overflowing usage yields no CPU-limit evidence,
never a fabricated zero or a qualifying comparison.

### 7.2 Local limits

```rust
pub enum LocalLimit {
    AddressSpace { bytes: u64 }, JobCommit { bytes: u64 },
    CgroupMemory { bytes: u64 }, SampledMemory { bytes: u64 },
    CgroupPids { tasks: u64 }, CpuTime { seconds: u64 },
}
pub struct InstalledLimit {
    pub configured: LocalLimit,     // as requested
    pub inherited: Option<(u64, u64)>, // soft/hard sampled at admission (Unix)
    pub normalised: u64,            // after page rounding for memory; tasks/seconds unchanged
    pub installed: Option<u64>,     // value set for this run, read back where possible
    pub mechanism: &'static str,
    pub effective_soft: Option<u64>, // seconds, CpuTime only; None until established
    pub effective_hard: Option<u64>, // seconds, CpuTime only
    pub swap: Option<SwapLimit>,    // Zero | NotLimited for CgroupMemory; None otherwise or not established
    pub outer: OuterRestriction,    // None | Known(u64) | Unknown (e.g. ancestor Windows job)
}
pub enum SwapLimit { Zero, NotLimited }
pub struct CpuLimitEvidence { pub signal: i32, pub cpu_us: u64 }
```

- Validation before spawn: at most one per kind; for memory, `bytes > 0`; rounded up to
  the page size P with checked arithmetic: `normalised = P * ceil(bytes / P)`
  (integer formula `((bytes - 1) / P + 1) * P`); `RLIM_INFINITY` rejected
  for `AddressSpace`, and values ≥ the platform maximum rejected (for `CgroupMemory`/`SampledMemory`, `u64::MAX`). Unsupported
  on this platform →
  `NotStarted{UnsupportedLimit}` at the supervisor boundary (phase-3
  refusal (7) when found while planning); the cgroup-specific phase
  rules below apply to post-admission capability loss. Installation
  failing for this run →
  `NotStarted{Limit(errno)}`; never silently ignored. A `doctor` probe is
  informative only; installation is checked per run.
- `AddressSpace`: soft = hard = min(normalised, inherited hard). This may
  **raise** an inherited soft limit (intended: the requested limit is the one
  in effect); a lower inherited hard limit is recorded in `installed` with
  `Note::LimitLowered`. An unprivileged child cannot raise it.
- `JobCommit`: set on the run's job and read back with
  `QueryInformationJobObject`; an ancestor job may impose a lower limit that
  cannot always be read → `outer = Unknown`.
- `CgroupMemory` (Linux only): requires usable delegation, `memory.max`,
  `memory.oom.group`, and readable leaf `memory.events.local`. No
  `memory.peak` requirement for enforcement. Set `memory.max = normalised`
  and read back the numeric value; mismatch is installation failure. Set
  and read back `memory.swap.max = 0` only when that interface exists:
  `swap = Zero`; absent → `swap = NotLimited`, still install the memory
  limit. Until the swap probe/installation has completed, `swap = None`
  (never a claim that swap is disabled). An existing interface that cannot
  be set/read back is installation
  failure, never a silent unlimited swap. `inherited = None`, `outer =
  Unknown` (ancestor restrictions may be lower), mechanism
  `cgroup_memory_max`. `installed` is the read-back value, not an ancestor's
  effective limit. Unsupported capability, no delegation/controller or a
  missing required interface found in phase 3 → configuration refusal
  (7), before admission. Any delegation setup (including controller
  enabling, supervisor migration or leaf creation), installation or
  placement failure after admission → `NotStarted{Limit(errno)}`, keeping
  partially created ownership resources for the cleanup service (§4.1).
  No configured cgroup limit → any probe/setup failure falls back to the
  non-cgroup path with `reason` recorded; child phase-pipe placement
  failure remains `NotStarted{Limit(errno)}`. Never silently substitute
  `AddressSpace` for a configured `CgroupMemory` limit.
- `SampledMemory` (macOS only): mechanism `sampled_phys_footprint`, installed
  threshold = normalised, `inherited = None`, `outer = None`, `swap = None`.
  The sampler is required even without requested measurements; it limits
  the complete group sum (§4.2), not the root peak. Unsupported sampling
  interfaces → `NotStarted{UnsupportedLimit}`, phase 3 as above.
- `CgroupPids` (Linux only): configured and normalised are task counts
  1..=4 194 304 (cpf policy, threads included); mechanism `cgroup_pids_max`.
  Delegation, planning, placement, setup-failure and leaf ownership rules
  are exactly the cgroup rules in §4.1; a pids-only request continues without
  memory accounting if optional memory setup fails. Install/read back leaf
  `pids.max` before spawn; `installed` is the readback, `inherited = None`,
  `outer = Unknown` (ancestor restrictions may be tighter), `swap = None`.
  `EAGAIN` from fork/clone is handled by the program; only the root-exit
  diagnostic note records hits. No new pids verdict or stop trigger.
- `CpuTime` (Linux, validated macOS): integer seconds 1..=86 400; mechanism
  `rlimit_cpu`. In `pre_exec`, soft = request, hard = soft + 1 s, checked;
  maximum hard is 86 401. Verify with `getrlimit` (also audited syscall
  wrapper); requested/effective values must match. Inherited soft/hard are
  recorded in seconds, infinity as null on the wire. A finite inherited
  hard below the requested hard refuses in phase 3 when known; a race or
  installation/readback failure gives `NotStarted{Limit(errno)}` through the
  phase pipe. Never silently lower CPU limits. `installed` and
  `effective_soft` are soft seconds, `effective_hard` hard seconds;
  until successful readback all three are null. `outer = None`, `swap = None`.
  Limits are inherited by children but each process has its own allowance.
  The kernel sends `SIGXCPU` at soft and `SIGKILL` at hard.

  **Classification policy, not proof:** `cpu_limit` is non-null iff the
  limit was installed, the waited root status is `SIGXCPU` or `SIGKILL`,
  no cpf termination request was committed for that root, and successful
  waited CPU usage (root + waited descendants, user + system) is ≥
  `effective_soft * 1_000_000 - 100_000` µs for `SIGXCPU`, allowing 100 ms
  for accounting granularity, or ≥ `effective_soft * 1_000_000` µs for
  `SIGKILL` (sent at the hard limit). Record `{signal, cpu_us}` using the
  actual signal number and that exact sum (wire `cpu_us: dur`). External
  signals and waited-child accounting can satisfy this policy without proving RLIMIT causality; no other
  status, missing accounting or child-only signal qualifies. This is
  `RootExited.cpu_limit` (required nullable), and the run record/summary's
  `cpu_limit`; not a `StopRequested` fact. Natural S evidence decides
  `cpu_time_limit`; natural judge evidence is a rule-5.1 crash, `NotRead`,
  with reason `cpu_time_limit`. First decisive fact wins as with memory.
- Existing mechanism tokens remain unchanged; `swap = None` for those
  kinds. At most four limits on Linux
  (`AddressSpace`, `CgroupMemory`, `CgroupPids`, `CpuTime`), two on macOS
  (`SampledMemory`, `CpuTime`), one on Windows; each
  independently installed. No changes to published judge limits: they
  never become local limits implicitly. Only the evidence rule of §6.4
  produces `memory_limit` / `MLE` or `cpu_time_limit` / `TLE`; other
  failures keep ordinary outcomes.
- `doctor` distinguishes compiled support, runtime probes and deferred
  features. `cpf test --jobs` is available. Build-cache diagnostics are
  storage §6.6; cache is opt-in, not an unavailable feature. Probe the same
  interfaces without moving cpf, enabling controllers or creating a run.
  Print fixed lines `cgroup memory accounting: available` or
  `cgroup memory accounting: unavailable (<reason>)`, and
  `cgroup memory limit: available` or
  `cgroup memory limit: unavailable (<reason>)`. Reasons: `not_delegated`,
  `interface_unavailable`, `accounting_failed`, or `unsupported_platform`;
  `unsupported_platform` applies outside Linux; on Linux no delegation
  takes precedence. Accounting availability additionally requires readable
  `memory.peak`; limit availability requires the §7.2 limit interfaces
  but does not require peak accounting. Absence is `interface_unavailable`,
  a failed read of an existing accounting interface is `accounting_failed`.
  If permissions cannot be established
  without mutation, report unavailable (`not_delegated`); availability is
  informative, never a promise of later installation. On macOS print
  `root physical footprint: available` and `sampled memory limit: available`
  when the live-self footprint read succeeds (and, for the limit, group
  enumeration also succeeds), otherwise
  `unavailable (<reason>)` on each line. This does not validate zombie
  accounting; `peak_memory` uses the sampled fallback until validated.
  Also print `cgroup pids limit: available` or
  `cgroup pids limit: unavailable (<reason>)` (`not_delegated`,
  `interface_unavailable`, `accounting_failed`, `unsupported_platform`),
  probing the required pids delegation/interfaces without mutation.
  Print `cpu time limit: available` on Linux and CI-validated macOS with
  audited wrappers; otherwise `cpu time limit: unavailable (<reason>)`
  (`not_validated`, `unsupported_platform`, `accounting_failed`). This is
  capability information; a particular request may still exceed inherited
  hard limits. Doctor never claims unvalidated macOS support.
  Other platforms use `unsupported_platform` for these macOS capabilities.

## 8. Console interaction

### 8.1 Raw `cpf run`

- Raw mode is one run in a short-lived `cpf` process.
- Output: readers → bounded queue (1 MiB per stream) → **forwarder thread**
  writing to `cpf`'s stdout/stderr. When the queue is full the reader stops
  reading (back-pressure); deadline and cancellation are unaffected. At the
  console flush deadline (2 s from drain start) unforwarded bytes are dropped
  (`ForwardIncomplete`) and the forwarder is abandoned: this is **logical
  forwarding abandonment** only. The run then finalizes, and its record and
  report are persisted, under the ordinary rules (§§5.2, 6.2) before `cpf`
  exits. **Raw-mode exception:** at exit, physical cleanup still
  pending (a stalled writer, an unreaped root after `ReapTimeout`) is
  abandoned to process teardown; an unreaped root is reparented to init. The
  record says so.
- Stdin: one helper thread reads `cpf`'s stdin into a 64 KiB queue → pipe to
  the child; EOF closes the child's stdin; a broken pipe stops forwarding. It
  may stay blocked in `read` until `cpf` exits; since raw mode is the whole
  process, no later interaction can lose input to it. The child is not the
  terminal's foreground group and must not read the terminal directly.
- `--json` / `--events` are rejected with raw mode. Exit statuses: report
  contract §5.5 (fixed statuses, the child's status is reported, never
  passed through).

### 8.2 Ctrl-C

- Unix: a self-pipe signal listener turns `SIGINT`/`SIGTERM` into a message
  handled on a dedicated control thread (neither the executor nor the
  creation thread). Windows: the `SetConsoleCtrlHandler` callback (its own
  thread) sends the same message. No cancellation logic runs in a signal
  handler.
- First notification: cancel the current job. On Unix, when cancellation
  then decides the exit status, `cpf` kills every registered run through its
  signalling capability (§3.1.6) immediately before re-raising the signal
  (report contract §5.3), as force exit does; this covers a run transferred during committed creation whose
  creation thread has not yet run its kill path (§3.4). Any later
  notification ≥ 100 ms
  after the first: **force exit** — take the live-run registry lock (never
  held across creation or any blocking call), kill every registered run
  through its signalling capability (§3.1.6), terminate per report contract
  §5.3 (Unix: re-raise the forcing signal; otherwise 6). No further
  intentional write to stdout or stderr begins after force exit starts.
  Creation in progress is not awaited (§3.4). Force exit is the one path
  where the final report is **not** guaranteed; records already persisted
  remain.

## 9. Jobs, events, report

```rust
pub enum Event {
    JobStarted  { seq: u64, job: JobId, kind: JobKind },
    RunStarted  { seq: u64, run: RunId, stage: Stage, digest: String },
    OutputChunk { seq: u64, run: RunId, stream: Stream, bytes: Bytes },   // fresh ≤ 4 KiB buffer
    RunFinished { seq: u64, run: RunId, summary: RunSummary },            // ≤ 9 KiB (report contract §3.7)
    Progress    { seq: u64, done: u32, total: u32 },
    JobFinished { seq: u64, job: JobId, verdict: JobVerdict, report: Option<ReportId>, dropped: u64 }, // ≤ 4 KiB
}
```

- A stress job's iteration runs emit
  `IterationRunStarted { seq, run: IterationRunId, stage, digest }` and
  `IterationRunFinished { seq, run: IterationRunId, summary }` instead of
  `RunStarted` / `RunFinished`, and the job emits `IterationStarted { seq,
  iteration: u64, seed: u64 }` and `IterationFinished { seq, iteration:
  u64, class }` instead of `Progress`; `IterationRunId` is
  `<iteration>.<role>` (stress contract §1). They are ordinary, droppable
  events (report contract §7.3). Builds keep `RunStarted` / `RunFinished`
  with their run ids.
- Every event carries a job-wide sequence number. When the transport budget is
  full, events other than `JobFinished` are dropped and counted. `seq`
  starts at 0 and is assigned in one critical section with the
  enqueue-or-drop decision; `JobFinished` takes the next number after the
  main channel is closed. The terminal slot is filled after report
  persistence (report contract §2.9 S), so `JobFinished.report` reflects
  it. `RunStarted` carries `execution` and `role` on the wire (report
  contract §7.3).
- **Terminal delivery**: the job stops all its producers
  (supervisors finished or transferred; transferred runs no longer emit job
  events), **closes the main channel**, computes `dropped`, then publishes
  `JobFinished` into a reserved single slot. Consumers drain the main channel
  until it is closed, then read the slot; `seq` may have gaps (drops), so
  closure, not `seq`, is the barrier. Guarantee: retained for a connected
  consumer until read; a disconnected consumer makes emission a no-op and
  never fails the job.
- `report` is a bounded identifier, set only after the report file was seen
  published; its path is derived from the job's run directory (storage contract).
  Otherwise `None`; the reason is in the delivered document's
  `persistence` member (report contract §4.11) and on stderr, never in
  `report.json`, which cannot contain its own persistence result.
- **Report:** finalized in memory → persisted (bounded by the persistence
  deadline; failure is `PersistError`, not a hang) → transported (`--json` to
  stdout). With `--json` the in-memory report is written to stdout **even if
  persistence failed**. Size is bounded by report contract §3.7 and the
  configuration contract's limit on runs per job. Transport failure (closed
  stdout, `EPIPE`) is a delivery failure; the process status follows report
  contract §5.2. A stalled stdout blocks the final write as
  in any CLI; all supervision is finished by then and force exit stays
  available.
- Guarantee, narrowed: one finalized in-memory report per job, except force
  exit and crashes of `cpf`; persistence and transport are separate,
  individually reported results.

## 9a. Connected runs (supervisor constraints)

Interactive judging follows the CLI foundation; connected-run mechanics
belong to the supervisor, with their contract in `../design-checkers.md` §5;
judge roles and sessions as jobs use them are §2.1.
This section fixes the constraints that the process supervisor must respect.

**Binding for the supervisor:**

- `StdinSource::Connected(PeerRef)`, `Sink::Connected(PeerRef)` and
  `deadline_group` exist and are rejected (`NotStarted{Unsupported}`)
  outside a session pair (`SessionSpec`).
- The ownership model admits a future owner of connection endpoints other
  than either run (§3.1 rule 1 applies unchanged).
- Admission (§3.3) can reserve two runs atomically: slots, credits and
  workers for both, or nothing.
- Nothing in §§3–6 assumes a run's stdin is a file or that its stdout ends in
  a sink owned by that run alone.

**Resolved by checkers design §5** (as implemented by
the session supervisor, runtime decision record §2.5); these replace the
provisional items of earlier versions:

- **Modes**: relay is the default and the only mode with dialogue byte
  counts, caps, transcript and idleness watchdog; direct mode (OS pipes
  between the two roots) is allowed and explicitly gives up dialogue
  accounting, which the report states as unavailable (checkers design
  §5.2). No relay overhead is ever subtracted.
- **Per-direction capacity**: each direction is an independent state
  machine with one chunk (≤ 64 KiB) in flight plus a queue of 256 KiB and
  4 096 records; a blocked destination back-pressures only its own
  direction; transcript records go to a separate bounded queue that
  forwarding never waits for (checkers design §§5.3–5.5).
- **Deadlines**: each root's own deadline starts when its creation returns
  (§6.3); the solution's is its run deadline, the interactor's that plus
  `interactor_allowance_s`; the session deadline starts at the later of
  the two starts and is the interactor's deadline plus 1 s. Violation
  attribution, the peer completion allowance, the final transport drain
  and descendant termination follow checkers design §5.6.
- **Start-up**: the pair is admitted atomically (slots, credits, workers
  for both, or nothing); a creation failure tears the other root down and
  records `NotStarted` and `Infrastructure` facts (checkers design §5.8).
  Half-close, `SinkGone` and endpoint ownership follow checkers design
  §5.3: I exit leaves its pipe and queued output draining to S under the
  existing bounded teardown rules; close follows EOF and queue drainage.
  Actual close and partial-forward observations are ordered by §9b.
- **Raw outcomes**: both run records and the session record keep raw
  terminations and the coordinator's observation order (`obs_seq`),
  without claiming causality or an exact exit order; verdicts are derived
  only by the reducer of report contract §2.12.

### 9a.1 Persistent session lifecycle

With `[check.interactive] persistent = true`, the selected ordered membership
is one session: S starts once, in its own run directory with one immutable
specification. Each case k starts a fresh interactor Ik in a separate run
directory, with Tk's arguments `<input> <tout> <answer> [<report> -appes]`.
S stdout goes to Ik stdin; Ik stdout goes to S stdin. S stdin is the
concatenation of the interactors' output. Ik output EOF never closes S stdin.
An empty membership starts no solution. Persistence requires relay mode and
interactor-only checking; the configuration and command restrictions are C
§9.1.1 and §9.7.

The session moves through **starting → case(k) → boundary(k) → … →
finalizing**. At Ik root exit the coordinator stops S→Ik delivery immediately.
It retains a read end of Ik's stdin, waits for Ik's process group/containment
to be confirmed gone, killing descendants under the interactor allowance,
and delivers Ik's remaining output queue to S. S is untouched by this cleanup.
Cleanup and flushing are bounded by the interactor allowance, while S keeps
running and its output is read and counted. Unconfirmed cleanup or failed
delivery follows the existing infrastructure/solution-evidence rules and
cannot admit the next case.

After containment and queued I→S delivery are complete, drain S→I for 50 ms.
Read S output without delivering it to the old interactor. **Unconsumed** is
all S bytes read but not delivered during the case/boundary, including the
queued suffix discarded at root exit and bytes over the output cap, plus
delivered bytes left unread in Ik's stdin pipe after containment cleanup.
Count each byte once. A positive count makes Tk `wrong_answer`, with message
`solution wrote N bytes after the case ended`, even if Ik accepted. Existing
cancellation and infrastructure precedence still applies. Readiness at or
after the drain cutoff must leave the bytes in S's pipe for the next case;
timer granularity must not extend the window. The next case gets new queues,
offsets, counters and timestamps while retaining S's endpoints.

Tk's ordinary verdict uses Ik's exit and APPES through `interactive_v7`.
S crash, limit or idle evidence observed in case(k), boundary(k), or the last
case's finalization belongs to Tk and replaces accepted Ik authority.
Rejected authority survives S teardown. A verdict is provisional until the
next interactor starts or the session finishes, including while preparing
the next interactor. Reconcile S readiness, cancellation and infrastructure
before committing that next start. Finalized earlier cases never acquire
later failures. At the first non-accepted case, close S stdin, stop S through
the existing peer-allowance teardown, and leave later members
`not_run{session_ended}`. Cancellation or infrastructure changes the active
case and leaves unstarted members `not_run{admission_closed}`. After a clean
last accepted boundary, close S stdin; S must exit 0 within the peer allowance
or the last case acquires S's failure.

S wall time is charged separately for each case, from Ik start to Ik root
exit. Boundary and finalization time are not charged to the next case.
The whole-session wall cap is the sum of those per-case deadlines plus
n times the interactor allowance plus 1 s. The S CPU budget is the sum of
per-case CPU limits (unlimited if any is unlimited). S's memory limit applies
to its whole-session peak. Its stdout/stderr caps sum the per-case caps and
are clamped to the 64 MiB dialogue cap. Every intermediate sum/product is
checked before clamping; overflow refuses planning (7). The interactor
allowance and idle watchdog restart for each case. S keeps one session seed;
each interactor gets its own seed. Reruns preserve recorded membership order
and seeds; a selector creates a new shorter session.

**Implementation checkpoint (S2b continuation 5):** checked planning, the
portable lifecycle, Unix boundary transport and shared-root process driver
are implemented. The engine's `run_judged_persistent_session` adapter stages
only the next I while supervising S, uses ordinary exit/APPES extraction,
finishes judge cwd accounting under supervision, records validation/authority,
and supplies the admission disposition. It recomputes provisional results
from finalized attribution, preserving earlier cases after cancellation and
Ik rejection after S failure. Unconsumed output has the exact byte diagnostic.
These are per-case participation records; the fresh-pair reducer still
requires its original closed pair and rejects them.

`Driver::prepare_next` retains ownership of the next program and its resources
through asynchronous staging. A failed stage closes admission without
inventing an admitted case. `run_next` owns I creation, bounded containment
cleanup, queued I→S delivery and the 50 ms drain. The retained child read end
stays blocking and close-on-exec while I runs; only confirmed containment and
closing the parent writer permit the final nonblocking drain. `finish` closes
S stdin, applies peer allowance and returns a single S record.

Per-case informative S wall deltas run from I admission through the next I
admission, or S exit for the last case, including boundary/extraction time.
They differ from the enforced wall charge (I start to I exit). CPU snapshots
sum root and waited-child CPU: Linux `/proc/<owned root>/stat` ticks and
Darwin `proc_pid_rusage` nanoseconds, normalized to microseconds. The final
snapshot uses waited accounting. A missing or decreasing snapshot makes
that delta unavailable; it never becomes a reported zero. Memory remains a
whole-session peak. Startup CPU before the first I is in the shared summary,
not its first per-case delta.

The report models, shared execution role, membership/position validation,
`session_ended` vocabulary and fsck reader path are implemented (§4.17).
The ordinary engine now plans one shared S followed by each test's optional
validator and I. It assigns committed run ids lazily, publishes S/I specs at
engine admission, queues each closed I record while supervising S, and
publishes the single S record after session cleanup. Every admitted member
owns its stream and metadata reservations; ordinary persistence settles the
references. The S spec records aggregate CPU/capture/session limits and a
stable deadline group named by S's run id. Its initial connected peer names
the first prospective I; subsequent I specs point at S in that same group.
Assets are rebased from plan paths to actual run paths, including after
build-cache hits. Compaction also updates the shared solution reference.

Each admitted case becomes a per-test report with attributed S evidence,
APPES data, resource deltas and the generated seeds. Unstarted cases retain
their complete ordered membership and shared S reference. A validator may
reject the next input without starting I: that test is `checker_failed`,
its I is `skipped{input_not_validated}`, and later members are
`not_run{session_ended}`. Earlier S evidence remains attributed through
finalization. Setup/cancellation before the first I produces a failure on
the first affected test without inventing participation facts.

The CLI planning gate is removed (continuation 6). Engine preparation uses
`Driver::prepare_next_judged_settled`: shared-S supervision signals a local
cancellation token and continues polling interrupted preparation until its
admitted validator's spec/record publication settles. The interrupted result
cannot reopen admission or reject the next case. S failure during this work
still belongs to the preceding boundary; the unstarted member remains
`not_run{session_ended}`. A validator stopped as subordinate cleanup does not
turn that ordinary session failure into job cancellation. Global cancellation
and infrastructure continue to replace the active provisional verdict.

Persistent reruns retain recorded membership order, including accepted and
unstarted members. A selector builds a shorter session in that order. They
reuse the shared S seed and each previously started I's seed. An unstarted I
has no original seed and draws one only if newly started. If no I started,
recover S's seed from its bounded, digest-verified retained spec; a required
missing seed refuses before admission. Persistence and seed declaration
changes also refuse. Every selected occurrence gets ordinary rerun metadata;
`reproduced` is null when the new occurrence has no session, false if a newly
started I had no original participation, and otherwise compares session
verdicts. Reruns publish no run fact or after-test hooks.

Engine fixtures cover interrupted validators, cancellation at admission,
cancelled metadata-credit acquisition and retention refusal. CLI fixtures
cover one PID across three cases, case-2 rejection, boundary bytes, S crash
between cases, final nonzero S exit, per-case wall deadlines, SIGINT, declared
solutions, pre-admission refusals, fsck and recorded-seed reruns. These Rust
tests have been added but not compiled or executed locally; no local build
was performed. The offline wire/size oracle and process-ownership audit pass.

Continuation 7 adds per-case format-3 recording through the existing bounded
nonblocking sequencer and disk worker. Each case reserves the existing
transcript bound before recording begins; after the worker joins, measurement
settles the reservation to retained bytes. S remains supervised during writer
finalization and retention measurement. At the next interactor's reconciled
start commit, a passing case starts background removal of its directory,
releasing retained bytes only after confirmed deletion. Every case reserves
its transcript during preparation before admission; the last case uses
session-end retention. Interrupted transcript finalization or an incomplete
boundary leaves a failed or gapped trace, never a complete playback source. Native compilation and Linux/macOS runtime verification remain required; no local build was run.
Human output and History/transcript views are implemented; active Live rows
still need membership/position integration.

## 9b. Transcript format and playback

### 9b.1 Ordered transport records

The earlier §9a / checkers design §5.4 description did not specify an
on-disk event codec or atomic ordering between opposite partial writes.
Format **2**, defined here, is required for playback. It is a separate
transcript version; new `job_report` documents use schema 2, while schema 1
remains readable (report §4.17). Old
transcripts stay readable as diagnostic excerpts but are not playable.

`transcript/` contains `meta.json`, `events.jsonl`, `s_to_i.bin` and
`i_to_s.bin`. Raw files hold bytes read in each direction, with contiguous
offsets. Meta uses report canonical JSON: `{schema: 2, mode: token, idle_us: dur?, complete: bool,
events: u64, s_read: u64, i_read: u64, s_forwarded: u64, i_forwarded: u64,
events_sha256: hex64, s_sha256: hex64, i_sha256: hex64}`; counts/digests
cover finalized files. `mode` is session/playback; `idle_us` records the
source session watchdog bound, null when disabled, so a saved trace never
needs its prunable source job to determine pacing. A complete trace has all files, no gap or transcript write failure,
terminal events and matching counters. A transport `write_failed` event
or a `broken_pipe`/`teardown` close is recorded session evidence, not
incompleteness: such a trace stays complete when everything else holds. Failed/gapped status in the run
record is authoritative even if meta could not be finalized. Each event
line is canonical JSON (≤ 512 bytes including newline), with common fields
`seq: u64` (consecutive from 0), `at_us: dur` (observation since session
start), `kind: token`, `direction: token?` (`s_to_i`, `i_to_s`, null for
process events). Variant fields are:

| Kind | Additional fields | Meaning |
|---|---|---|
| `read` | `offset: u64, bytes: u32` | raw bytes appended, 1–65 536, direction-local contiguous offsets |
| `forward` | `offset: u64, bytes: u32, s_observed: u64, s_delivered: u64` | exactly one successful partial write, accepted prefix only; references an already read, not previously forwarded range |
| `eof` | `offset: u64` | source read returned EOF at final read offset |
| `close` | `offset: u64, reason: token, s_observed: u64, s_delivered: u64` | destination write endpoint closed at final forwarded offset; reason `eof`, `peer_exit`, `broken_pipe`, `teardown` |
| `write_failed` | `offset: u64, os_error: i32?` | no successful prefix hidden by the error |
| `root_exit` | `side: token, termination: object` | `solution` or `interactor`, raw status in report §4.5 status form |
| `gap` | `first: u64, last: u64, records: u64, bytes: u64` | dropped event range; never complete |

Forward/close observations in **both directions** are committed through one
transport sequencer. A nonblocking write and its successful-prefix event
commit, including the counters sampled for it, form one ordered operation
against the opposite direction; it never holds the sequencer across a
blocking write. `s_observed` is total S bytes read by cpf at that operation;
`s_delivered` is total S bytes forwarded to I. These are different facts.
The two S counters are sampled immediately before this write increments
forwarded counters (I→S writes do not increment either S counter).
Ordering with read/EOF/exit observations uses the same sequencer. No claim
is made about peer reads or causality. A discarded/cancelled suffix can
never be recorded as forwarded. A partial write creates one record per
successful prefix, even within one read chunk. I root exit does not close
S stdin: cpf drains I's pipe and queued output, forwarding to S under the
existing peer allowance, final drain and teardown bounds (checkers design
§§5.3, 5.6). Source EOF propagates only after every queued byte is written.
Record the actual destination close at its real ordered position, after
those forwards; a broken pipe or bounded teardown may instead end delivery
with explicit incomplete-delivery evidence. No forward occurs after close.
The `peer_exit` close reason does not turn a source root exit into an
immediate close of the destination; root exit has its own record.

Recording never blocks forwarding on disk. Queue saturation records gaps
and makes playback unavailable, retaining the existing coalescing policy.
The 65 536-record per-direction cap includes new event kinds and partial
writes; the 512-byte record ceiling and existing raw-byte caps keep E §5.4
transcript reservations finite. The amended §5.4 reservation includes
meta.json separately.
Final bytes not forwarded are retained evidence, never playback input.

**Persistent extension: format 3.** This is format 2 with meta `schema: 3`
and `persistent: {session: u32, position: u32}` after `mode`, identifying the
schema-2 job session and its zero-based case position. Each I run owns one
transcript directory; all offsets, timestamps and S observation/delivery
counters restart for that case. S's root is shared, so the trace requires
Ik's root-exit event and I→S closure, and records an S exit only when actually
observed before that case's terminal boundary. It never fabricates an S exit
for a live shared root. I→S `close{reason: eof}` closes that case's logical
direction after its queued output has reached S; the shared physical S stdin
remains open for the next interactor.

At case end, S→I ends with `boundary`, carrying `offset`, `s_observed`,
`s_delivered` as for `close`, and `unconsumed: u64`. It closes that direction
in the trace after the bounded boundary drain; no later forward belongs to
that case. It replaces the ordinary S→I `close{reason: eof}` and does not
claim physical S stdout EOF. The count equals the case's report counter.
Other format-2 ordering, hashing, cap, gap and completeness rules still apply.
A passing persistent case starts background removal of its transcript when
its verdict becomes final at the next interactor's start commit, after
reconciling S readiness, cancellation and infrastructure (§9a.1). Every case
reserves its transcript during preparation before admission (§5.4), with
`NotStarted{RetentionBudget}` on refusal. Preparation does not finalize the
preceding verdict. Removal of its transcript and extracted `tout` starts at
commit without awaiting disk I/O, so normal supervision and dialogue continue.
At most one passed predecessor's measured trace remains in flight while the
successor runs; join it before preparing another successor. Removal uses the
workspace lease and the existing measured-removal rules: confirmed deletion
releases the charge, while failure keeps the bytes charged and emits
`JudgeScratch{TranscriptKept}` (or `StagedCopyKept` for `tout`), in case order in
the final report. Reuse the cached cleanup result without retrying; successful
transcript removal reports `SessionTranscript::Removed`. Join every removal
task before job end on success, cancellation, infrastructure failure or early
termination, with the job owner still held. The last case and every case not
`passed` use session-end retention; a failing case keeps its transcript.

Format-2 readers refuse format 3. The interactor-side reader accepts it,
feeds only successful S→I prefixes, and closes the fresh I's stdin at
`boundary`. Solution-side playback of a persistent case is unavailable:
a case depends on earlier cases (C §9.1.1). Interactor playback still writes
a format-2 diagnostic playback trace: its actual input close is `close{eof}`
after feeding the recorded successful prefixes. The source's format-3 files
are frozen without alteration. UI transcript selection and display are per
case; playback keys use the current interactor for persistent cases.

### 9b.2 Playback lifecycle

Readers treat traces as untrusted: bound meta to 1 024 bytes, lines to
512 bytes, records/raw files to §5.4 caps, and reject duplicate/unknown
fields, invalid enums and overflowing integers. Require consecutive seq,
monotonic at_us, read ranges matching raw files, forward ranges exactly
covering successful prefixes without overlap or skipped bytes, no forward
after destination close, source EOF/final offsets consistent, and both
session root exits plus an I→S close. Recompute s_observed/s_delivered
from the preceding ordered events and compare to each recorded gate;
verify all lengths/hashes and terminal status against available session
metadata. A `complete` flag alone is never sufficient. `gap` is legal only
in an incomplete diagnostic trace.

Select and verify a complete format-2 source, freeze its files into
`inputs/transcript/` with exact reservations and hash verification, and
build current S or copy preserved S (C §9.6). Source paths are ids resolved
within retained storage, never arbitrary commands. No I or checker runs.
Before admitting S, reserve **69 273 600 B** for the new format-2 playback
transcript under §5.4, in addition to the source-copy reservations; refusal
is `NotStarted{RetentionBudget}` like any admission reservation. Convert it
at S's resources-released milestone like a session transcript reservation.
One managed S runs with ordinary current limits, output capture and
termination. It is a diagnostic run, not a judged session or a run fact;
no test score, group credit or acceptance claim is published.

In paced mode, each recorded I→S **forward** prefix is a playback chunk.
Release it once observed S output bytes ≥ its `s_observed`, in trace order;
do not use bytes merely read from I or a whole-read-chunk approximation.
Partially writable chunks keep their remaining suffix before the next
chunk. At a recorded I→S close, wait for the same gate and all preceding
eligible prefixes, then close S stdin. Use the actual recorded close,
including forwards drained after I exit; neither the root-exit record nor
the end of the raw I file substitutes for that close.
Timestamps do not impose sleeps. `--eager` removes byte gates, feeding all
recorded forwarded I→S prefixes as fast as backpressure permits, then
reproducing its close. It never includes an unforwarded suffix.

Compare **all newly observed S output** against the original raw S→I read
stream (not only its forwarded prefix), in byte order and without decoding.
At the first mismatch, stop feeding, close stdin and continue supervising
S under its deadline. No mismatch authorises an unbounded wait. Playback
uses the source nonzero idle bound, or 1 s when it was disabled; it measures
time without a successful feed write or newly observed S byte. At expiry
commit a diagnostic idle stop and terminate S through ordinary teardown;
the ordinary wall deadline can still stop it first.

After final drain, choose one diagnostic outcome in this order: first
different in-range byte → `diverged`; an observed byte beyond expected
length → `extra_output`; no prior difference and committed playback idle
stop → `stalled`; otherwise fewer bytes than expected → `premature_eof`;
exact byte equality → `matched`. The first mismatch's kind is immutable
even if S later prints extra bytes. Report first offset and expected/actual
byte when meaningful (report §4.16). Compare raw final S termination
separately with the recorded solution termination; matching bytes with a
different termination must say so. A wall/CPU/memory stop is still visible
in S's ordinary execution even with `matched` bytes. Failed observation is
infrastructure, not a fabricated byte outcome; cancellation stays cancellation.

The replay trace uses the same format under `<S-run>/transcript/`, with
recorded feed events in place of I writes and S's actual output/events.
It has no invented interactor root-exit event, has `mode: "playback"` in
`meta.json`, and is not itself a playback source.
Playback is a diagnostic heuristic: altered read chunking, buffering and
timing can change behavior even when the bytes match. Persistent multi-case
sessions remain refused.

### 9b.3 Interactor-side playback (schema-2 job reports)

`cpf interactor-test --replay-transcript SOURCE [--eager]` mirrors §9b.2
against the **current interactor only**. SOURCE is `<job>/<test-id>`,
`<job>/<I-run-id>`, or a saved stress failure id (`transcript/candidate`).
Selection counts all occurrences before eligibility filtering, including
ambiguous test/run suffixes. The same complete, failed, relay format-2
source checks and hashes apply. Windows refuses before admission.
There is no `--replay-binaries` modifier.

Before admission, own verified copies of the original test input and answer
from the job's frozen `inputs/` snapshot (including repeated occurrences)
or failure bundle. Missing input/required answer refuses 7 with
`interactor playback needs the recorded test input`; current `answer = none`
permits absent answer. Current catalog/live test files are never substituted.
Build the current interactor through its normal role target/build recipe,
with current profile, environment and limits. Stage private input/answer
and assets in a fresh run directory; create a fresh empty `tout`, with a
fresh APPES report path. Append the ordinary interactor argv
`<input> <tout> <answer> [<report> -appes]`, followed by argv seed where used.
Apply the recorded numeric I seed to the current argv/env seed mode when
available; otherwise use the ordinary current seed policy.

Feed recorded **S→I forward** prefixes in `seq` order. In paced mode a
prefix is released after actual I output observed reaches the count of
**I→S read** bytes preceding that prefix in the recorded event stream;
do not use `s_observed` as an I gate. Eager removes these gates. Close I
stdin at the recorded S→I close, after preceding forwards (and its paced
observed-byte gate). Never feed an unforwarded S suffix. An unmet gate
without progress for source `idle_us`, or 1 s when absent, gives `stalled`.
Normal wall/resource bounds still apply.

Compare all I stdout against recorded `i_to_s.bin`: the outcomes and first
byte offsets are exactly §9b.2's matched/diverged/extra_output/premature_eof/
stalled. Compare I termination separately, then derive its own judge result
using the normal exit/APPES `judging::own_result` path and compare the full
result object with the recorded I judge result. Reliable execution uses
job verdict `diagnostic`; only all three matches exit 0, otherwise 1.
Cancellation, supervisor/transport error and incomplete cleanup produce no
byte diagnostic or actual judge comparison, retaining ordinary precedence.

Record the new format-2 trace under `<I-run>/transcript/`, with actual I
output and fed S prefixes, one I root-exit event and no invented S exit.
Its meta has `mode: "playback"`, plus `side: "interactor"` immediately
after mode. Format-2 solution playback retains its existing meta shape
(implicit solution side); both playback forms are ineligible as sources.
The same 69 273 600-byte reservation and ownership/finalization rules apply
using the replayed root's release milestone. Job report §4.17 specifies
side, byte counts, judge comparison, execution role and human labels.

## 10. Acceptance criteria for supervisor tests

The combined amendment fixtures are report contract §9.10; their owner
rules in this document apply to those rows as well as the existing cases.

### 10.1 Deadlines, once

Milestones: timer fire, kill requested (t_k), root exit observed (t_r),
cleanup result (t_c), drain start (t_drain_start, §5.2), reader stopped
(t_s), capture frozen (t_f), record finalized (t_rec), record persisted
(t_p), resources released (t_rel). Each bound is a **fixed policy deadline**
(exact, from §5.5) plus a **test allowance** in brackets. Allowances are for
the Linux container, ×2 on hosted Linux CI and ×4 on macOS and Windows CI,
an assumption about hosted runners; policy deadlines are never scaled.

| Path | Bound |
|---|---|
| timer fire → t_k | [50 ms] |
| t_k → t_r, normal tree | [250 ms] |
| t_r → t_c | cleanup deadline 1 s [+ 50 ms] |
| t_c → t_drain_start, immediate reap | [50 ms] (reap follows verification) |
| t_c → t_drain_start, consuming-wait retries (Linux or macOS) | ≤ remaining time to the reap deadline (2 s from t_k, or from t_r without a prior kill) [+ 50 ms]; past it the run is transferred and the reap-timeout row applies |
| t_drain_start → t_s, pipes closed by the tree | [100 ms] |
| t_drain_start → t_s, pipe held outside containment (Unix `setsid`) | drain 500 ms [+ 100 ms]; `NoEofBeforeDrainDeadline` |
| t_s → t_f, healthy sinks | [100 ms] |
| t_drain_start → t_f, stalled sink | sink finalisation 5 s [+ 100 ms]; `WriteStalled` |
| t_f → t_rec | [100 ms] |
| t_rec → t_p | healthy, **idle queue** (no artefact queued or being written at the enqueue call): [100 ms]; accepted behind a backlog or after a credit wait: by the persistence deadline, t_rec + 5 s (credit wait + queue residence + write) [+ 100 ms]; stalled disk: persistence 5 s [+ 100 ms], `PersistError` |
| t_rec → t_rel | healthy [100 ms]; stalled writer: [100 ms] after it returns |
| normal exit, **healthy path only** (no pre-exit kill, immediate reap, prompt EOF, healthy sinks; the post-exit containment kill still runs): t_r → t_f | (t_c − t_r) [+ 250 ms]. Escaped-pipe, retry and stalled-sink paths use their rows above |
| reap-timeout path (Linux opt-in, uninterruptible fixture) | transfer at t_k + reap 2 s [+ 100 ms]; t_rec ≤ transfer + drain 500 ms [+ 100 ms] |

### 10.2 Fixtures and invariants

- **Readiness and identity:** `cpf-fixture` gets a test-only control channel
  from the harness (an extra descriptor/handle, outside §3.5's rule,
  documented as test-only). Each fixture process writes
  `READY <pid> <start-id>\n` (Linux `/proc/<pid>/stat` start time; macOS
  `proc_pidinfo` start time; Windows creation time) and **blocks until the
  harness acknowledges**, so identities are pinned while alive; on Windows
  the harness also holds a handle to each descendant before acknowledging.
  Messages are ≤ 256 bytes; readiness and acknowledgement time out after 5 s,
  and on timeout the harness kills the fixture's containment unit and fails
  the test.
- **Gone** is two separate assertions: *no live identity* — Unix
  `kill(pid, 0) = ESRCH`, a different start-id, or state `Z` (a killed
  descendant may stay a zombie until someone reaps it); Windows the held
  handle is signalled. *Entry disappeared* — only in tests where the harness
  is a Linux child subreaper (`PR_SET_CHILD_SUBREAPER`) and reaps the
  descendants itself.
- **Leak checks:** warm up 50 runs, then 5 batches of 100; counts taken only
  at a quiescence point (all runs at resources released, cleanup service
  empty). fd / handle counts, thread counts and service occupancy MUST be
  equal at every batch boundary; the supervisor's owned-resource debug counter
  MUST be 0.
- **Memory:** fixture allocates N MiB and writes one byte per page.
  Linux/macOS peak RSS in [N, N + 16 MiB + baseline], baseline = N = 0 in the
  same test. Windows peak working set in the same interval (touching pages
  makes them resident; trimming under memory pressure is the known risk, so
  N ≤ 256 MiB); job commit in [N, N + 32 MiB + baseline] (commit includes
  image and CRT heap reserve). macOS RSS requires validation of the accounting method first.
- **Cap boundaries** at budget 4096: 4095 / 4096 / 4097 bytes, both streams,
  `File` and `Discard` sinks, `Kill` and `Discard`; `stored` never exceeds
  4096.
- **Flood:** 64 MiB on both streams concurrently (stress suite, required in
  CI).

### 10.3 Required cases (each needs a fixture, injection point, invariant and bound)

Immediate exit before/during/after observer registration; forced pidfd
failure → polling; `waitid` / `wait4` errors incl. `ECHILD` (injected) →
§3.1.6; worker pre-creation failure → `NotStarted{Worker}` (injected); limit
failure in `pre_exec` (phase-tagged) vs other spawn failure (generic); kqueue
success vs error receipt; Windows `WAIT_FAILED` (injected);
cancellation before commit, during creation, after commit; cancellation and
force exit during a blocked creation (injected); drop of the public future in
every §3.2 state; root exit with descendants holding stdout / stderr /
neither; late `OutputBudget` after root exit; timer and exit ready in one
wakeup (injected supervisor delay, both orders); pending overlapped read
during cancellation and completion racing `CancelIoEx`; `ConnectNamedPipe`
pending and failing (injected); permanently stalled sink (FUSE/stub) with its
reservation held until the writer returns; sink write error (tiny tmpfs on
Linux, failing stub elsewhere); report persistence stalled and failing; event
consumer stalled for 10 000 runs and terminal ordering by `seq`; cleanup
capacity and thread-credit exhaustion (5th concurrent admission refused);
transferred run's logical record within its bound while physical cleanup
continues; enumeration error, truncation (injected small buffer), short
`proc_pidinfo` return and zombie members on Linux and macOS; `/proc`
prerequisite failures and `hidepid` mounts (injected) → `Unverified`; Windows
zero-byte read completion and `ERROR_BROKEN_PIPE` as EOF; late persistence
rename after `PersistError`; persistence credits with a controlled writer
and clock, throughput on a real filesystem (platform evidence), queue
saturation then report, permanently stalled persistence thread, normal and
late completion settlement and cancellation in a credit wait (report
contract §9.2); budget breach plus an independent write error
(both reported); `ACTIVE_PROCESS_ZERO` never delivered
(port not associated) still `Confirmed` by polling; Windows inside a
compatible outer job and inside one forbidding nesting; address-space limit
with a lower inherited hard limit; `Connected` variants and `deadline_group`
rejected outside a session; real Ctrl-C and second Ctrl-C (after CLI integration).
The iteration lifecycle cases (one live iteration,
retirement deadline, release after removal, per-iteration settlement,
cancellation between and during iterations, plateau ceilings) are stress
contract §10.1.
Every §5.6 outcome with a real program on Linux and
macOS (report contract §9.8), a program that renames `cwd/` and creates a
new `cwd/` holding a different output file before exiting (collection and
scratch removal use the directory the program was started in, through the
handle, and judge the file written there), an output file that grows
during the bounded read (injected read size), a barrier-controlled
descendant that renames or replaces the output file between the pathname
observation and the confirming listing, a stalled listing and a stalled
extraction write at the sink finalisation deadline (the worker transferred,
its partial copy removed by itself, the poller only settling credit and
reservations; the `cwd/` step skipped), an output-file worker refused at
admission, and cancellation during a blocked staged-input write (§5.6
handoff).

Persistent transcript retention also requires these Linux/macOS fixtures
(report contract §9.6.4, J-P19–J-P22):

| Fixture / interruption point | Required observation |
|---|---|
| Chatty accepted cases followed by a failing last case; budget headroom holds one live reservation plus one or two measured traces | Each case reserves before admission and records a transcript; passed prefixes start background transcript/`tout` removal at the next reconciled start commit; earlier removal joins before another preparation; last failure retains format 3 |
| Failing middle case | Earlier passed traces removed, failing trace retained, later members `not_run{session_ended}` |
| Cancellation during next-I preparation/creation, before commit; cancellation with committed removal in flight | Before commit the previous verdict can change and its trace stays; after commit it remains passed and can be removed; all removal tasks join and reservations settle or drop exactly once, budget returns to baseline before job end |
| Failed early removal, then clear the fault before report assembly | Same `TranscriptKept` warning and case order, charge unchanged, trace present, no retry at report assembly; session continues; `tout` follows its independent removal result |
| S failure, infrastructure, unverified containment or interrupted transcript measurement before the next start commit | No early deletion of provisional evidence; preparation-time reservations settle exactly once; existing settlement fallback conservatively charges an unmeasured trace; any earlier spawned removal is joined |
| Removal delayed beyond the idle timeout while the next I waits for its prompt/reply | Dialogue proceeds while removal is in flight, verdict unchanged; success, ordinary failure and cancellation join the worker before returning, with budget at baseline |
| Transcript reservation refused during preparation | `NotStarted{RetentionBudget}`, no new interactor admission, provisional predecessor evidence kept; no deferred unavailable-transcript path |

### 10.4 Memory accounting and limits

| Platform / case | Required observation |
|---|---|
| Linux delegated CI (prepare directory with sudo, chown runner, enable `+memory`, move test process there) | real interface probe; one initialisation before first spawn, own node emptied, cpf in supervisor, distinct leaves for runs, `memory.oom.group = 1` read back |
| Linux shared manager cgroup, no v2, read-only subtree or missing controller | no rearrangement; fallback `wait4`/optional `RLIMIT_AS`; `peak_memory` null `not_delegated`; explicit `cgroup_memory` refused in phase 3; ordinary CI always exercises fallback |
| Linux unsupported capability or missing required delegation/interface in planning, explicit cgroup limit | phase-3 refusal (7) before admission; no controller enabling, migration or leaf creation; optional memory absence does not refuse pids-only |
| Linux required controller enabling / supervisor migration / leaf creation or required readback fails after admission, explicit cgroup limit | that run `NotStarted{Limit(errno)}`; no fallback; marker, lease and partial ownership retained for cleanup service; no child phase-pipe record required; pids-only optional memory failures use §10.5's continuation rule |
| Linux probe or any parent-side setup failure, no configured cgroup limit | non-cgroup fallback, `reason` recorded; partial ownership retained for cleanup service, no partly configured leaf used |
| Linux failed/short child placement write (with or without configured limit) | phase pipe records placement and errno (`EIO` for short write); `NotStarted{Limit(errno)}`, no user code runs and no fallback retry; ownership retained for cleanup service |
| Linux touched allocation, successful cleanup | simultaneous charged `memory.peak` next to wait4 RSS, `final` only at `populated 0`; final reads before leaf removal |
| Linux missing peak / missing local events / accounting read failure | `interface_unavailable` vs `accounting_failed`; memory limit may work without peak; missing required memory local events in planning refuses explicit memory limit (7), loss during post-admission installation of that memory limit → `NotStarted{Limit(errno)}`; pids-only optional memory setup failure disables memory accounting and continues; absent/unreadable exit evidence never yields MLE |
| Linux memory and swap limits | page rounding, readbacks, swap `zero` vs `not_limited`; existing-but-failing swap interface fails installation; ancestor lower limit recorded `outer unknown` |
| Linux own OOM / global or ancestor OOM / no kills | exit observation → local-counter snapshot → `RootExited` → peer teardown; both local counters positive → memory evidence even at exit 0 after child OOM; kill alone → ordinary outcome plus note; oom alone → ordinary outcome |
| Linux natural judge exit 0 after child OOM; either profile, confirmed/unverified cleanup | `RootExited{memory_limit: true}` is decisive crash, `NotRead`, no report/`tout` extraction, no checker admission or `AuthorityComplete`; no extraction infrastructure fact required |
| Linux `Stopped` root, both counters positive | true on exit allowed; earlier stop keeps its decisiveness, no second decisive exit; batch class still follows §6.4 |
| Linux escaped process group and nested child cgroups | `cgroup.kill` removes them; injected absence tests recursive fallback on the 5.4 path; `populated 1` never confirms cleanup |
| Linux crash/recovery | empty owned stale subtree removed bottom-up; live/reused pid, wrong uid/mount/start identity, missing marker, nonempty subtree or uncertain ownership left alone; failed leaf removal recoverable |
| macOS 13+ zombie fixture touching known N MiB | non-reaping observation → identity-bracketed footprint read → wait4 order; validate lifetime peak against N and same-test baseline; no descendant coverage claimed |
| macOS unavailable/failed zombie read | root sampled max `partial`, `sampled`; no successful root read → null `accounting_failed`; sampling counters retained even with successful final read |
| macOS steadily growing group and several processes individually below limit | complete sum above threshold → `memory_sample_limit{bytes}`, SIGKILL, MLE; equality does not kill |
| macOS incomplete samples, disappearing pids, enumeration cap, read failure or sum overflow | incomplete count increases, no kill from that sample; bracket-validated root values still retained; no sample history |
| macOS injected PID reuse between identity/footprint reads, group departure or identity-check failure | start-time/pid mismatch or wrong `pbi_pgid` drops that process contribution, sample incomplete, no limit trigger; invalid root read excluded from root peak |
| macOS sampler lifecycle | credit reserved pre-spawn, immediate sample, target 10 ms, delayed ticks skipped; stop/join/transfer at existing deadlines, no thread/credit leak |
| macOS spike shorter than interval / group escape | possibly missed, never asserted as a guaranteed kill |
| Batch sampled stop committed, then wall reconciliation (also earlier wall/output/cancellation then sample) | first committed trigger keeps class; later wall violation diagnostic, MLE retained after sampled stop; inverse cases keep earlier trigger, no MLE |
| All | simultaneous trigger arbitration (§6.3), verdict precedence (§6.4), unsupported configured limit vs per-run installation failure, doctor lines/probe reasons; caps and decimal counters per report contract |

### 10.5 Pids and CPU limits

| Case | Required observation |
|---|---|
| Linux delegated pids, alone and with memory/AS/CPU | +pids enabled along owner path, leaf pids.max numeric readback before placement, cpf remains uncapped in supervisor; thread and fork fixtures get EAGAIN at the task count |
| Pids-only, memory usable at probe then optional +memory enabling or memory.oom.group write/readback fails; repeat with explicit memory limit | pids-only continues with ownership/containment and pids.max verified, memory accounting disabled with reason, no memory-exit evidence; explicit memory request gives NotStarted Limit after admission; required ownership/containment/pids failures still give NotStarted Limit |
| Missing pids delegation/controller/interface, macOS | phase-3 refusal 7 without mutation; post-admission loss instead NotStarted Limit, no fallback |
| Local events present/absent/unreadable; populated 0/1/unknown at root exit | local preferred; only absence permits hierarchical fallback; count > 0 note with scope and provisional; failed reads no inferred hit; later cleanup cannot rewrite snapshot or verdict |
| CPU integer boundary and inherited hard restrictions | soft=request, hard=request+1, readbacks and InstalledLimit; inadequate inherited hard phase-3 refusal or phase-pipe installation failure |
| Linux and macOS 13+ CI: CPU burner, handler ignores SIGXCPU then hard kill | SIGXCPU evidence with waited CPU ≥ soft − 100 ms (accounting granularity); non-cpf SIGKILL needs ≥ soft; exact signal/cpu_us recorded; macOS unsupported until validated |
| External SIGXCPU/SIGKILL below threshold; cpf SIGKILL; missing/overflow usage | no CPU evidence, ordinary outcome; policy may qualify an external signal above threshold, explicitly not causal proof |
| Child burners, threads, waited vs unwaited descendants | per-process inheritance, no shared tree CPU budget; evidence sum scope root + waited descendants documented |
| CPU exit versus wall/sample/output/cancellation, same wakeup and earlier commits; measured wall beyond deadline + 50 ms with timer callback uncommitted | exit observation first; qualifying natural CPU exit cannot be replaced by pending wall or later wall reconciliation, wall violation diagnostic only; existing committed stop preserved; other eligible measured violations retain precedence; memory over CPU when both natural evidence policies qualify; no synthetic CPU stop |
| Interactive S/judge CPU natural exit in each checking mode | S cpu_time_limit; judge crash NotRead, no extraction or authority completion, no checker after decisive I exit; first decisive fact preserved |
| Crash accounting ordering | counter snapshot before own teardown, capability cleared before wait4, waited evidence frozen before RootExited and peer teardown; failed wait retains infrastructure rules; no signal after numeric identity release |

## 11. Guarantee caveats and rationale

- `pids.max` counts tasks (threads too), not merely processes, and refuses
  creation with `EAGAIN`; it does not kill the program or select a verdict.
  The root-exit pids diagnostic is provisional while population remains
  or cannot be established; hierarchical fallback may include descendants.
- `RLIMIT_CPU` is per process, inherited, with one second between soft and
  hard. Forked children each have their own budget; waited accounting can
  include descendants and is not the same scope as enforcement. CPU-limit
  classification from signal plus usage is policy, not proof of causality.
  macOS availability depends on 13+ CI validation; unvalidated behaviour
  refuses explicitly in phase 3.

- Linux cgroup accounting charges cache and kernel memory as well as
  process memory; `memory.peak` is not RSS. `memory.max` is a kernel charge
  limit, not a promise of an exact observed ceiling; ancestor/global
  pressure can kill too. Swap is prevented only with recorded `swap: zero`.
  `oom_kill_observed` is evidence, not causal attribution; the two-counter
  MLE rule is policy.
- Cgroups and process groups are not a sandbox: a same-UID program with
  delegated write permissions may move itself outside the cgroup, change
  controls or interfere with observation. Cgroup teardown covers group
  escape only while descendants remain in the cgroup subtree.
- macOS group sums are sequential and count shared physical pages more than
  once. Sampling has a 10 ms target, no maximum delay or overshoot bound;
  spikes between samples can be missed. Root lifetime peak excludes
  descendants; a sampled root peak is only a lower bound. Group escape
  escapes measurement and the sampled limit.
- Linux's 5.4 floor uses pre-opened `cgroup.procs` writes, not
  `clone3(CLONE_INTO_CGROUP)` (5.7+); absent `memory.peak` (5.19+) means
  unavailable measurement, absent `cgroup.kill` (5.14+) uses recursive
  teardown. Probe interfaces, including backports/restrictions, never
  kernel version strings.
- Cleanup confirmation is an observation by a stated algorithm, with
  `Unverified` where it cannot run; `Unverified` does not block a pass. It is
  not a proof against escape or reaping by third parties.
- Deadlines use a fixed 50 ms grace and deterministic reconciliation. Unix
  supervisor stalls can still produce false violations, recorded via
  `method`.
- A stalled stdout may block final transport after supervision has finished;
  persistence is bounded separately.
- Neither orderly exit nor force exit waits for an in-progress creation. On
  Unix an unregistered child may survive `cpf` for an unbounded time, at most
  one per job (§3.4).
- Hosted Linux CI allowances are the Linux allowances ×2 and macOS/Windows
  CI allowances ×4, an assumption about hosted runners; policy deadlines are
  never scaled.
- Fixture readiness uses a bounded, test-only control channel outside the
  inheritance rule instead of lossy `OutputChunk` events.
- Unix observers need no thread (pidfd, kqueue or polling); all workers exist
  before any child, and one pre-created polling thread is the only recovery
  route.
