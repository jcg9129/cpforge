# Checkers and interactors (design)

Status: **v7.2, frozen** (dialogue-cap amendment §5.5; v7.2 ratifies the
judging, stress and file-based I/O contracts: candidate header provenance
§2.1, answer states §3, judge-extraction failures §6.1 rule 5.4, stress
save rules §8, scope §§9, 11, 12). Covers custom checkers per problem,
adaptive/adversarial interactors and two programs communicating.
Supersedes design §6.4. Exact rules are in the configuration contract
§9.1, the execution contract §2.1, the report contract §§2.11–2.13 and the
stress contract.

Feature scope: checkers and interactive judging follow the CLI foundation;
the connected-run mechanics (§5) belong to the supervisor and record events
and provenance but derive no verdicts (§11). Supervisor mechanics
(ownership, deadlines, capture, cleanup, persistence, cancellation arbitration)
are `contracts/execution.md` (cited *E §n*) and are not restated; comparators
are `compare-spec.md`; CLI exit codes are `contracts/report.md` §5.

This is cpforge's **local policy**, not a claim about how any judge decides.

## 1. Roles and result model

| Role | Runs | Decides |
|---|---|---|
| Comparator | built in | output vs answer |
| Checker | user program, after S finished | input, output, answer |
| Interactor (I) | user program, concurrently with the solution (S), connected to it | the dialogue; may be adaptive |
| Validator | user program, on test input | input well-formedness |

Every role is an ordinary execution spec (configuration contract): built from source
(`checker = { sources = ["checker.cpp"], language = "cpp", profile = "testlib" }`)
or a prebuilt path; never from scraped data (design §7).

Every checker-like result is normalised into one model:

```rust
pub enum CheckResult {
    Passed,
    Failed { kind: FailKind },               // WrongAnswer | PresentationError
    Scored { raw: Decimal, scale: Decimal },  // §4
    Unchecked { reason: UncheckedReason },   // NoAnswer, CheckingUnverified, CheckingInterrupted
    CheckerFailed { class: CheckerFailClass },
}
pub enum CheckerFailClass {
    DeclaredFail,         // testlib FAIL / exit 3
    ProtocolUnsupported,  // outcome, exit code or attribute outside the profile
    ReportInvalid,        // missing, malformed, oversized, undecodable, disagreeing report
    ArtefactInvalid,      // tout missing or oversized (§6.4)
    Crashed,              // signal, own limit, Linux memory evidence, peer-allowance expiry
    TestDataError,        // answer/validator problems detected by cpf
}
```

`CheckerFailed` is never WA and never a zero score; execution evidence of
every process is kept beside the result (E §6).

## 2. Invocation profiles

### 2.1 `testlib` checkers and interactors

```
checker    <input> <output> <answer> <report> -appes
interactor <input> <tout>   <answer> <report> -appes
```

- The report arguments are **always** passed; an authoritative testlib
  interactor without them does not exist in cpf. `<report>` is a
  fresh path in the run's private directory (storage contract).
- **Tested header:** the profile is pinned to one `testlib.h` version,
  recorded in `docs/testlib-profile.md` and exercised in CI against a copy
  vendored for CI only (pinned by commit and hash, never shipped). Users
  compile against their own header. A checker cpf builds records the hashes
  of its source and of a **candidate** header: the single captured
  `testlib.h` beside every source, which a quoted include would resolve to
  first. The candidate is not proof of the header compiled, since cpf does
  not observe a compiler's file accesses; without one the reason is
  recorded. It also records the compiler and flags; a prebuilt checker is
  `provenance = "declared"`.
- **Observable outcome matrix**. cpf sees only the exit code and the
  report; it never infers which source call produced them. Rows are
  observable combinations for the tested header:

  | Exit | APPES `outcome` / attributes | cpf |
  |---|---|---|
  | 0 | `accepted` | `Passed` |
  | 1 | `wrong-answer` | `Failed{WrongAnswer}` |
  | 2 | `presentation-error` (also the default header's unexpected EOF) | `Failed{PresentationError}` |
  | 3 | `fail` (also what `quitpi()` produces: the header's unset-points failure) | `CheckerFailed{DeclaredFail}` |
  | 7 | `points` with a `points` attribute | `Scored` (§4), only if scoring is enabled |
  | `PC_BASE_EXIT_CODE + n` | `partially-correct` with `pctype` | `CheckerFailed{ProtocolUnsupported}` |
  | any other code | any | `CheckerFailed{ProtocolUnsupported}` |

  `points` is the attribute value **as received** (the header rounds when
  emitting). A prebuilt binary built with custom exit remaps or the
  unexpected-EOF option cannot be detected from its output: the profile is a
  **declared default profile**, and such builds are a provenance restriction
  stated in the report (`provenance = "declared"`), not a detected error.
- **Report:** read with a bounded read (at most 64 KiB + 1 byte, §5.5).
  Accepted encodings are the declared `windows-1251` (testlib's default) and
  `UTF-8`. The message (4 KiB kept) comes from the report; stderr is
  diagnostics only. **No fallback to stderr.**
- **Staged validation**; the first failing stage decides, and nothing
  is inferred from an invalid or partial document:
  1. execution facts of the judge process (own limit, signal, Linux
     `RootExited{Natural, memory_limit: true}` regardless of status, or
     peer-allowance expiry → `Crashed`; a judge that cannot start is
     infrastructure, E §6.4), decided before reading anything (§6.1 rule 5);
  2. report present, size ≤ 64 KiB, declared encoding decodable →
     else `ReportInvalid`;
  3. XML well-formed → else `ReportInvalid`;
  4. schema: known element, known `outcome` value, attributes known for it,
     `points` matching §4's grammar → else `ReportInvalid`;
  5. support, checked **separately**: the exit code is one the profile
     supports (0, 1, 2, 3, 7), and the outcome is one it supports and the
     mode allows (§6.3); either unsupported → `ProtocolUnsupported`;
  6. agreement: the supported exit code and the supported outcome form a row
     of the matrix (e.g. exit 0 + `wrong-answer` → disagreement) → else
     `ReportInvalid{Disagreement}`.

### 2.2 `simple` checkers

`checker <input> <output> <answer>`. Exit 0 = OK, 1 = WA; other codes,
signals, own limits, or Linux memory evidence (§6.1 rule 5.1) → `Crashed`
(memory evidence overrides exit 0/1). Message: stderr (1 KiB kept). Exit status
cannot reveal intent (an unhandled exception with exit 1 looks like WA); the
profile description says so, and authors who need the distinction use
`testlib` or a wrapper. Not available for interactors.

### 2.3 Validators

Own profiles; invalid input is `TestDataError` for the test, never a solution
verdict:

- profile `testlib` (in the validator role): input on stdin, exit 0 valid;
  anything else is "validation failed (invalid input and validator error
  are indistinguishable)", with stderr kept.
- profile `simple` (in the validator role): `validator <input>` and stdin;
  exit 0 valid, 1 invalid, anything else validator error.

Memory/CPU-limit class evidence precedes the exit-code rules: even raw exit 0
with `memory_limit` is `validation_failed` for `testlib`, or a validator
crash for `simple` (report contract §2.11 B5/B7). A CPU-limit class uses
the same B5/B7 failure rules, with B7 reason `cpu_time_limit`.

The profile names are the checker's (C §9.1.2); what they mean depends on
the role they are declared for.

### 2.4 Other conventions and paths

Kattis output validators and DMOJ checkers are later adapters onto
`CheckResult`; until then a wrapper run as a custom command translates to a
supported profile. Library Checker uses testlib. All paths are
absolute inside the run's private directory, which is also the `cwd`;
declared assets are copied in. This is wiring, not isolation.

## 3. Answers

- Absent by accident, deliberately none and legitimately empty are three
  different states, and `tests.toml` already tells them apart without a new
  key: an `answer` naming a missing file is an unhealthy catalog entry that
  refuses the job; an omitted `answer` is deliberately none; an `answer`
  naming a zero-byte file is legitimately empty (C §9.1.4).
- `answer = "file"` (default): with a checker or interactor, a selected
  test whose answer is deliberately none is a configuration error before
  anything runs. With the built-in comparators such a test stays
  `unchecked`, because a comparator cannot run without an answer while a
  checker could misjudge a fabricated one.
- `answer = "none"`: an explicit author assertion that the problem's judges
  accept an empty answer; cpf passes an empty file for a test without one.
  Rejected for the built-in comparators.

## 4. Scores

- `scoring = "pass_fail"` (default) or `{ points = true, scale = S,
  aggregation = "sum" | "min" | "groups" }`; `S` is an integer, `1 ≤ S ≤ 10^9`.
- `raw` is the report's `points` attribute: grammar `[0-9]+(\.[0-9]+)?`, at
  most 18 significant digits, no exponent, no sign; it must satisfy
  `0 ≤ raw ≤ S`; anything else fails **stage 4** of §2.1 →
  `CheckerFailed{ReportInvalid}` (never clamped).
- Per-test score on a points problem: `Passed` → `S`; `Scored` → `raw`;
  `Failed` (WA/PE) → `0`, because the judge said so; an S execution failure
  decided by §6 (TLE, RE, OLE, session limit, idle) → `0`.
  CPU-limit solution failures also give `0`.
  `CheckerFailed`, `Unchecked`, cancelled and
  infrastructure results have **no** score.
- Aggregation in fixed point: values are `i128` in units of 10^-9 (exact for
  the grammar above up to 9 fractional digits; more fractional digits fail
  stage 4). `sum` = Σ per-test scores; `min` = the minimum. Any selected test
  without a score makes the non-group aggregate **`incomplete`** (with how many tests
  are missing), never a number; zero selected tests gives **`no_tests`**, not
  a number. A scored result is final only after authority completion (§6.1).
- With `scoring = "pass_fail"`, a points result is `ProtocolUnsupported`.
- Groups (C §9.1.5) use points `aggregation = "groups"`, or compare
  `scoring = { groups = true }`. At most 64 groups; every enabled test has
  exactly one assignment (patterns or per-test `group`, dual assignment
  errors), and `requires` is an acyclic graph. Policies are `min` (default)
  and `mean`; the old test aggregation token `sum` is unchanged and is not
  a group policy. Test fraction is score/scale, or 1/0 for pass/fail;
  compare overrides on points problems give scale/0.
- Report contract §2.13 is the exact arithmetic and state definition:
  `floor(10^9 * points * aggregate(f))` with checked i128, one division per
  group. `incomplete` (including incomplete requirements) precedes `blocked`
  (non-full requirements), `full` (all fractions 1), `partial` (positive policy aggregate,
  not full), `zero` (zero policy aggregate). Value equality never proves full for zero-point
  groups or values rounded to zero. Min compare groups are all-or-nothing;
  mean compare groups can earn partial credit.
- Only groups with all tests selected contribute total/max. Cut or untouched
  groups are reported incomplete and excluded; counted incomplete groups
  make the total incomplete. Selection `complete` means all enabled tests
  selected, otherwise `partial`; total full requires complete selection and
  every counted group full. `scored` exits 0 iff full. Compare group scores
  leave the ordinary job verdict/exit unchanged. `interactor-test` good
  solutions must give each selected test full credit, independent of groups.
- Batch overrides use named checker roles (≤ 16, checker profiles, same
  scoring mode/scale) or a comparator; only used checkers build once.
  Effective-judge answer policy, declarations and report names/overrides are
  C §9.1.5 and report §§2.11, 4.4, 4.6. Stress ignores overrides and groups;
  its score threshold applies to the single iteration test.

## 5. Connected runs (supervisor)

### 5.1 Wiring

```
 S.stdout ──► [relay: forward, count, transcript] ──► I.stdin
 S.stdin  ◄── [relay: forward, count, transcript] ◄── I.stdout
 S.stderr, I.stderr ──► independent capture (E §5)
 I argv: per profile (§2.1)
```

Only I receives the input path (wiring, not isolation). Interactive S uses
stdin/stdout only; file-based I/O for S in an interactive problem is refused
at load (§9).

### 5.2 Modes

| | Relay (default) | Direct (`--direct`) |
|---|---|---|
| Path | S ↔ cpf ↔ I | OS pipes S ↔ I |
| Dialogue byte counts and caps | enforced | **unavailable**, reported as such |
| Transcript, idleness watchdog | available | unavailable |
| stderr capture, deadlines, kill | yes | yes |
| Timing | adds scheduling per hop; extra buffering can hide write-before-read deadlocks | closer to a judge, not equal |

This chooses the direct-mode budget semantics that E §9a left open: direct
mode explicitly gives up dialogue accounting. The report records the mode and
queue capacities; no relay overhead is ever subtracted; no PTY or
language-level unbuffering unless explicitly requested.

### 5.3 Relay per direction

Each direction has independent buffering and backpressure. Only the
nonblocking transport observation sequencer of E §9b is shared between
directions; no lock is shared with disk transcript writing:

```
Open ──(source EOF; queue drained to dest)──► HalfClosed (close dest write end)
Open ──(dest broken pipe)──► SinkGone (stop reading; close source read end)
HalfClosed | SinkGone ──► Closed
any ──(session teardown)──► Closed (pending I/O per E §4.3 completion rule)
```

- Reads ≤ 64 KiB; each chunk is written immediately, partial writes
  continued, `EINTR` retried. In flight per direction: one chunk plus a queue
  bounded by bytes **and** records (§5.5). A blocked destination
  back-pressures only its own direction.
- Source EOF propagates after queued bytes were written. EOF means "all
  writer handles closed" and can come before or after process exit. On I
  root exit cpf keeps draining I's pipe and forwarding its queued output
  to S; only after EOF and queue drainage does it close S stdin. The
  existing peer allowance, final drain and teardown bounds (§5.6) still
  apply to inherited writer handles and blocked destinations. Expiry or
  a broken pipe can leave explicitly incomplete delivery; root exit alone
  never discards queued bytes. Format 2 records the actual close at its
  position in the ordered stream (E §9b).
- `SinkGone` closes the upstream read end so closure reaches the writer as a
  broken pipe; it never drains and discards.
- Transcript records go to a separate bounded queue with its own worker;
  forwarding never waits for it (§5.4).

### 5.4 Transcript

Format 2 is normative (execution contract §9b.1, storage §§6.1, 7.2): raw
per-direction read bytes plus an ordered event stream and hashed metadata.
Each successful **partial write** gets its exact forwarded prefix and a
shared cross-direction sequence position, atomically with the write/counter
observation; I→S events carry both S bytes observed and S bytes delivered
to I. EOF, destination close/half-close (including the close after draining
I's output following its exit), write failure and root exits have explicit
ordered records. A read chunk is never a forwarding/turn boundary.
Cross-direction order is cpf's
observation order, not causal order or peer-read evidence. The old prose
left codec/atomic partial-write ordering unspecified; old-format traces
remain diagnostic excerpts, not playback sources.

- When the transcript queue or retention cap is full, records are dropped and
  **coalesced** into one gap per contiguous dropped range (byte range and
  record count); at most 64 gap markers per direction, further gaps merged
  into a final counter.
- A permanent transcript write failure sets `transcript: failed{error,
  at_offset}` in the session's in-memory run status (part of the finalized
  record, E §6.2), not only a marker in the failed file.
- A gapped or failed transcript is a diagnostic excerpt.

### 5.5 Limits

| Resource | Measurement | When | Retention | Overflow action | Attributed to |
|---|---|---|---|---|---|
| Dialogue output per direction | bytes accepted from the writer (relay) | live | — | 64 MiB: kill writer | writer: S → OLE; I → `Crashed` |
| Relay queue per direction | bytes and records | live | — | 256 KiB / 4096 records: back-pressure, no loss | — |
| Transcript | bytes and records per direction | live | 1 MiB / 65 536 records | drop + coalesce (§5.4) | — (status only) |
| stderr of S, I | E capture | live | 1 MiB each | discard beyond retention (retention only, not an execution limit) | — |
| Report | file size, bounded read | after exit | 64 KiB | `ReportInvalid` | the role that wrote it |
| `tout` | file size, bounded read | after I's cleanup | 64 MiB | `ArtefactInvalid` | I |
| Session event record (§6.1) | facts | live | ≤ 17 facts (32 reserved), ≤ 16 KiB serialized (§6.1 bound) | `internal_policy_error` (unreachable: bounded by construction) | — |

Files are checked after the writer is gone; their growth during the run is
not limited (E §5.4: no quota promise for files a program writes itself).

**Dialogue cap** (v7.1): the cap counts bytes
the relay **reads** from the writer. The relay forwards at most the cap,
detects overflow on byte `cap + 1`, and then keeps reading and **discards**
(`discarded_over_cap`) within the existing deadlines, so the destination
still sees EOF after source EOF and queue drainage. A breach observed after
the writer exited is still recorded as `StopRequested{writer,
OwnLimit(DialogueOutput)}` at its observation position (not backdated), with
no kill and `RootExited` unchanged; if the role already has a stop fact, it
is diagnostic only. Earlier decisive facts still win (§6.2), so a late
breach does not guarantee OLE; a naturally exited I keeps the ordinary
validation rules.

### 5.6 Deadlines and grace

| Phase | Default | Meaning |
|---|---|---|
| S wall deadline | problem's local limit | S's own limit; includes waiting for I and relay scheduling, without compensation (stated in the report, with S CPU, I CPU and session elapsed) |
| I wall deadline | S's deadline + `interactor_allowance_s` (1 s) | I's own limit |
| Session wall deadline | max of the two above + 1 s | the whole session |
| **Peer completion allowance** | `peer_allowance_s` = 1 s | after the first root exits, the other root's time to exit; expiry is a failure of the late role (§6.2) |
| **Final transport drain** | ≤ 500 ms | after the last root exit, queued bytes and transcript records are flushed; undelivered bytes recorded as `delivery_incomplete{direction, bytes}` (evidence, not a verdict input) |
| Termination | E §4, §5.2 | kill, cleanup, capture freeze |

**Order:** root exits → peer completion allowance → final transport
drain → descendant termination by the E kill path (group kill, cleanup
verification, capture freeze). Descendants are therefore still alive during
the drain; bytes they write then are forwarded or counted like any other.
**Loss accounting:** `delivery_incomplete.bytes` = bytes observed (read from
the source) − bytes forwarded − `discarded_over_cap` (§5.5); bytes never read from the OS pipes are
`unknown` and reported as such, never counted.

Fixtures cover both ends: a draining destination receives every byte within
the allowance; a destination that stops reading yields bounded,
explicitly incomplete delivery.

### 5.7 Idleness watchdog

Off by default. `idle_s = N` (relay only): the timer starts when both roots
are created and restarts on every **successful forwarding write** in either
direction (bytes accepted by the destination pipe, which may still sit in its
buffer). Expiry while both roots are alive stops the session with "no
successful forwarding observed for N s", never "missing flush"; the report
gives bytes read, forwarded and queued at that moment.

### 5.8 Start-up and teardown

The pair is admitted atomically (E §9a). If either creation fails, the other
is torn down (`Teardown(Infrastructure)`); the record gets a
`NotStarted{role, reason}` fact for the role that failed and an
`Infrastructure` fact (§6.1 item 8): a session that cannot be created is
`infrastructure` (E §6.4), unless the reason is `CancelledBeforeStart`. A
follow-up checker that cannot start is `NotStarted{checker}` likewise.

## 6. Verdict

### 6.1 Session event record

The session coordinator keeps an in-memory, bounded, lossless record of
**facts** (distinct from the lossy event transport, E §9). Each fact has two
positions:

- `obs_seq`: the order in which the coordinator recorded it (unique);
- `decision_pos`: the position it is **attributed** to for the verdict.
  `decision_pos = obs_seq`, except `ValidationDone` (attributed to that
  judge's `RootExited`: the judge decided when it exited, even if its report
  is read later) and `AuthorityComplete` (attributed to the `ValidationDone`
  that completed it).

**Facts** (exhaustive):

| Fact | Payload | Emitted by |
|---|---|---|
| `Started(role)` | — | supervisor |
| `NotStarted { role, reason }` | E's `NotStarted` reason | supervisor |
| `CheckerSkipped { reason }` | `NotEligible` \| `Cancelled` | initial feature release |
| `StopRequested { role, cause }` | see below | supervisor |
| `CancelRequested` | — (at most one: later requests are not facts) | supervisor |
| `RootExited { role, status, provenance, memory_limit, cpu_limit }` | E `Termination`; `Natural` \| `Stopped(obs_seq)`; `bool` (Linux memory); nullable `{signal, cpu_us}` (CPU evidence, item 4) | supervisor |
| `CleanupResult { role, cleanup }` | E §4.4 `Cleanup` | supervisor |
| `ValidationDone { role, outcome }` | see below | initial feature release |
| `AuthorityComplete { result }` | `Passed` \| `Failed` \| `Scored` | initial feature release |
| `Infrastructure { detail, suppressed }` | detail kind + text; count of later conditions (`u32`, saturating) | supervisor |

`StopRequested` records a **policy trigger**, not proof that a kill occurred
(§5.5: a late dialogue-cap breach has no kill). Stop causes: `OwnLimit(Wall | DialogueOutput | Memory)`, `PeerAllowanceExpired`,
`SessionLimit`, `Idle` (**decisive** causes), and `Teardown(PeerDecided |
Cancel | Infrastructure)` (never decisive). A macOS sampled stop emits
`OwnLimit(Memory)` before signalling. Its peer gets `Teardown(PeerDecided)`
after that decisive fact; Linux memory evidence similarly permits peer
teardown after its decisive natural exit (item 4). An address-space limit
only makes allocation fail inside the program; that alone is no memory
evidence (E §7).

`ValidationDone` outcomes: `Ok(Passed | Failed | Scored)` (only these three
`CheckResult` variants), `Failed(DeclaredFail | ReportInvalid |
ProtocolUnsupported | ArtefactInvalid)`, `Unverified`, `NotRead`. A testlib
judge's validated exit 3 / `fail` is `Failed(DeclaredFail)`.

**Emission contract** (what makes the record complete):

1. **Start.** Each role gets exactly one of `Started` / `NotStarted`; the
   follow-up checker (modes `checker`, `interactor+checker` only) gets exactly
   one of `Started` / `NotStarted` / `CheckerSkipped`. In mode `interactor` no
   checker fact exists.
2. **Stops.** At most **one** `StopRequested` per role: the first trigger
   recorded for it. Later triggers for a role already being stopped are
   diagnostics in the event transport, not facts. Simultaneous triggers are
   ordered by the same-wakeup order below, so the recorded one is
   deterministic.
3. **Teardown** stops are issued only after a decisive fact
   (`PeerDecided`), a `CancelRequested` (`Cancel`) or an `Infrastructure`
   fact (`Infrastructure`) already in the record.
4. **Exit and cleanup.** Every started role gets one `RootExited`, then one
   `CleanupResult`. After observing a Linux root exit, read the leaf
   `memory.events.local` for a memory-enabled leaf before recording
   `RootExited` (E §4.1). Its `memory_limit` is true iff that read succeeds
   with both `oom > 0` and `oom_kill > 0`; false without a memory-enabled
   leaf or when counters are
   unavailable/unreadable, with the reason noted in the run. Freeze this
   evidence before recording the fact, regardless of root status (exit 0
   after a child OOM included). Other platforms set it false; macOS uses
   the stop fact. `memory_limit: true` is allowed with `Stopped(n)`, but
   adds no decisive fact: the stop came first and keeps its decisiveness.
   `cpu_limit` is required nullable evidence under E §7.2: installed
   RLIMIT_CPU, root SIGXCPU or SIGKILL not requested by cpf, and waited
   user+system CPU (root plus waited descendants) ≥ soft seconds × 1 000 000
   − 100 000 µs for SIGXCPU (100 ms accounting granularity slack), or ≥ soft
   seconds × 1 000 000 µs for SIGKILL, sent at the hard limit.
   Freeze `{signal, cpu_us}` before
   recording the exit and before any peer teardown based on it; this is
   policy, not proof of causality. Waited accounting/identity ordering is
   E §4.1's crash path; preserve the observed exit order while completing
   the bounded wait. Missing/overflow usage gives null, never a stop fact.
   After observation of a qualifying natural CPU exit, an uncommitted wall
   trigger and later wall reconciliation cannot replace it; an earlier
   committed stop remains decisive (E §6.3). A stopped root has null CPU
   evidence under this policy (cpf requested termination), and no second
   decisive exit. Memory wins if both natural evidence policies qualify.
5. **Validation.** Every **started judge** (I, and the checker when
   started) gets exactly one `ValidationDone`, recorded after its
   `CleanupResult`, decided by the first rule that applies:
   1. root `Stopped` (any cause), or `Natural` with `memory_limit: true`
      (whatever its status), or `Natural` with non-null `cpu_limit`,
      or `Natural` with a crash status (a signal
      or abnormal termination; for `simple`, also an exit code other than
      0 and 1, §2.2) → `NotRead`; no report or `tout` is read. The stop
      or natural crash is the judge's decisive fact (or, for `Teardown`,
      none). `OwnLimit(Memory)` and a natural memory exit give
      `CheckerFailed{Crashed, role, reason: memory_limit}`; the latter is
      one crash fact even when its status also signals a crash. A natural
      CPU exit gives `CheckerFailed{Crashed, role, reason: cpu_time_limit}`
      (memory reason wins if both); one decisive exit, never a report read,
      extraction, or authority completion from that judge;
   2. cleanup `Incomplete` → `NotRead` (step 1 decides: infrastructure);
   3. cleanup `Unverified` → `Unverified`; nothing is read (§6.4);
   4. cleanup `Confirmed`: read the report (and, for I, `tout`) and run
      §2.1 stages 2–6 (§2.2 for `simple`) → `Ok(result)`, or `Failed(class)`
      including `Failed(DeclaredFail)` for a valid testlib `fail`.
      An `Ok` I result outside its authority row (§6.3) is
      `Failed(ProtocolUnsupported)`; the row check applies to `Ok` results
      only, never to `DeclaredFail`. If reading or extracting the judge's
      report or `tout` fails on cpf's side (a reservation refusal or an I/O
      error on an artefact that passed the presence, type and size checks;
      E §2.1), the outcome is `NotRead` and an `Infrastructure` fact with
      detail kind `judge_extraction` is recorded in the same wakeup
      (item 8), or, when the record already has its one `Infrastructure`
      fact, that fact's `suppressed` count is incremented. The failure is
      cpf's, not the judge's, so it never becomes a checker verdict.
6. **Checker start decision.** Taken once, after S and I are both
   closed: a role is closed by its `NotStarted`, or by its `CleanupResult`
   (for I, followed by its `ValidationDone`). Eligible iff the record so
   far has no `Infrastructure`, no decisive fact (§6.2 table), no
   `CancelRequested`, and `ValidationDone{I, Ok(Passed)}`. Natural memory
   exits of either S or I are decisive, so cannot admit a checker; a
   memory-stopped I is `NotRead` and cannot admit one either. Natural CPU
   exits are equally decisive and preclude checker admission. Eligible → start
   (`Started` or `NotStarted`); otherwise `CheckerSkipped{Cancelled}` if a
   `CancelRequested` exists, else `CheckerSkipped{NotEligible}`.
7. **Authority.** `AuthorityComplete` is recorded **iff** its prerequisites
   hold, immediately after the completing `ValidationDone`:
   - mode `interactor`: `ValidationDone{I, Ok(Passed | Scored)}`;
   - modes `checker`, `interactor+checker`: `ValidationDone{I, Ok(Passed)}`
     and `ValidationDone{checker, Ok(r)}` for any `r`.
   Its result is the completing `ValidationDone`'s result. Rule 5.1
   precludes an `Ok` validation or authority completion from a stopped
   judge or a judge with a natural memory/CPU-limit exit. If S's memory exit leads
   to peer teardown and I is `NotRead`, no authority completion is required;
   if I independently validates successfully, the iff rule still applies.
8. **Infrastructure.** At most one fact: the first condition; later ones
   increment `suppressed`. E §6.4 infrastructure conditions visible in other
   facts (non-cancel `NotStarted`, cleanup `Incomplete`, status `Unknown`)
   are also recorded as this fact when observed.

**Bound** (by construction from the contract): per role, start 1,
`StopRequested` ≤ 1, `RootExited` ≤ 1, `CleanupResult` ≤ 1 (3 roles: ≤ 12);
`ValidationDone` ≤ 2; `AuthorityComplete` ≤ 1; `CancelRequested` ≤ 1;
`Infrastructure` ≤ 1. **Total ≤ 17.** The record reserves 32 facts.
Serialized form (the JSON in the run record, E §6.2): a fact carries only
bounded summaries of E data (the `Termination` variant with its integers and
static NTSTATUS name, the `Cleanup` variant with its count or reason tag, the
`NotStarted` reason kind with its integer codes); each role's full E
`RunRecord` is stored beside the record under E's own ≤ 64 KiB bound (E §6.1).
Every fixed field is bounded (integers ≤ 20 digits, enum tags from a fixed
list; `Scored` values in **canonical** form, rendered from the fixed-point
value of §4 without leading zeroes or trailing fractional zeroes, so
≤ 10 integer + 1 + 9 fractional = 20 characters), so a fact without text is
≤ 512 bytes (including the required `RootExited.memory_limit`: the
root-exit encoding at maximum scalar widths is 317 bytes, including
`memory_limit: false` and non-null CPU evidence); the only text fields, the `NotStarted` reason text (e.g. an I/O error message)
and `Infrastructure.detail`, are ≤ 256
bytes **after** JSON escaping (truncated at an escape boundary, with
`truncated: true`). The fact payload sum is
17 × (512 + 256) = 13 056 bytes; including array brackets and 16 commas
gives **13 074 bytes ≤ 16 KiB**. A test
serialises the largest instance of every variant and asserts both figures.

**Same-wakeup order and trigger arbitration** (the single total order,
also used by E §6.3 for batch runs; `obs_seq` of facts delivered by one wakeup):
**repeatedly record the smallest currently eligible fact** by kind, then stop
subcause, then role; a fact is *eligible* once all its causal prerequisites
are already recorded. Prerequisites: `RootExited` after the role's `Started`
and its `StopRequested` (for `Stopped`); `CleanupResult` after `RootExited`;
contract items 3 and 5–8 (teardown after its cause, `ValidationDone` after
`CleanupResult`, the checker decision after S's and I's closure,
`AuthorityComplete` after its `ValidationDone`, `Infrastructure` from the
condition it reports); `NotStarted{CancelledBeforeStart}` after
`CancelRequested`. Kind order, exhaustive over the variants above:
`NotStarted` < `RootExited` < `CleanupResult` < `ValidationDone` <
`AuthorityComplete` < `CheckerSkipped` < `Started` < `CancelRequested` <
`StopRequested` by cause
(`OwnLimit(Wall)` < `OwnLimit(DialogueOutput)` < `OwnLimit(Memory)` <
`PeerAllowanceExpired` < `SessionLimit` < `Idle` < `Teardown(PeerDecided)` <
`Teardown(Cancel)` < `Teardown(Infrastructure)`) < `Infrastructure`; role
order `S < I < checker`, then stream `stdout < stderr` if applicable.
For trigger arbitration, cancellation uses the `CancelRequested` position;
E's `WallDeadline`, `OutputBudget(stream)` and `MemorySampleLimit` use
the corresponding own-limit positions (output budget shares the dialogue
output position). Batch runs use this order restricted to their triggers;
interactive runs include all session triggers. A ready wall deadline
participates even if its timer callback has not run: an already overdue
live role gets its wall stop before a simultaneous memory sample. The first
committed trigger for a role wins across wakeups (E §6.3). Cancellation
precedes stops here so same-wakeup arbitration agrees with E's existing
cancellation priority. The selection is a deterministic topological order,
so it has no cycles. Exits before timers matches E §6.3: a timer that fires
is preceded by the non-blocking exit check, so an exit already available is
ordered first.

**Closure:** the verdict is computed only on the **closed** record: every
item of the emission contract that applies has happened. Facts never change
afterwards. **Determinism:** the same closed record, authority mode and
scoring always reduce to the same verdict (different schedulings may produce
different records).

### 6.2 Reduction (policy "interactive-v7")

`reduce(record, authority, scoring) -> SessionVerdict`, a pure function over
closed records. Positions are `decision_pos`.

**Decisive facts** (with their verdicts):

| Decisive fact | Verdict |
|---|---|
| `StopRequested{S, OwnLimit(Wall)}` | TLE |
| `StopRequested{S, OwnLimit(DialogueOutput)}` | OLE |
| `StopRequested{S, OwnLimit(Memory)}` | `memory_limit` |
| `StopRequested{S, PeerAllowanceExpired}` | TLE ("did not exit after the interactor finished") |
| `RootExited{S, Natural, memory_limit: true}` (any status) | `memory_limit` |
| `RootExited{S, Natural, memory_limit: false, cpu_limit: evidence}` | `cpu_time_limit` (TLE, "time limit (cpu)") |
| `RootExited{S, Natural, memory_limit: false, cpu_limit: null}` with nonzero exit or a signal, not normalised (§6.5) | RE |
| `StopRequested{I or checker, OwnLimit(_) or PeerAllowanceExpired}` | `CheckerFailed{Crashed}` (memory stop: role and reason `memory_limit`) |
| judge `RootExited{Natural, memory_limit: true}` (any status) | `CheckerFailed{Crashed, role, reason: memory_limit}` |
| judge `RootExited{Natural, memory_limit: false, cpu_limit: evidence}` | `CheckerFailed{Crashed, role, reason: cpu_time_limit}` |
| judge `RootExited{Natural, memory_limit: false, cpu_limit: null}` with a crash status (rule 5.1) | `CheckerFailed{Crashed}` |
| `StopRequested{_, SessionLimit}` | `session_limit` (shown as TLE (session)) |
| `StopRequested{_, Idle}` | `idle` |
| `ValidationDone{_, Failed(class)}` | `CheckerFailed{class}` (incl. `DeclaredFail`) |
| `ValidationDone{_, Unverified}` | `Unchecked{CheckingUnverified}` |
| `ValidationDone{I, Ok(Failed{kind})}` (a valid rejection by I, any mode) | WA / PE |

Not decisive: `Teardown` stops, `ValidationDone{_, NotRead}`,
`ValidationDone{_, Ok(_)}` except I's rejection, `NotStarted{_,
CancelledBeforeStart}`, `CheckerSkipped`. A secondary I exit after a decisive
S fact is evidence only.

**Domain invariants** (checked by step 0): the emission contract (items
1–8) holds, including consistency of `CheckerSkipped`, `ValidationDone` and
`AuthorityComplete` with the facts they depend on; `Stopped(n)` refers to the
role's `StopRequested`; a `NotStarted{_, CancelledBeforeStart}` has a
`CancelRequested` before it; **decisive facts have pairwise distinct
`decision_pos`** (rule 5.1 makes a judge's crash and its `ValidationDone`
exclusive; the memory/CPU/ordinary exit rows are mutually exclusive, and
every other decisive fact has its own `obs_seq`), so no tie
order between decisive facts is needed; the §6.1 bound. A
`ValidationDone{_, NotRead}` after a `Confirmed` cleanup of a judge that
exited naturally with `memory_limit: false`, `cpu_limit: null` **without** a crash status
(so rule 5.1 does not apply) is
valid iff the record has an `Infrastructure` fact (rule 5.4 extraction
failure). That the fact is recorded at or before that `ValidationDone`'s
wakeup is a producer obligation like the same-wakeup order: the record
carries no wakeup boundaries, and `Infrastructure` sorts last in a wakeup,
so step 0 checks only its presence; a `NotRead` from
rule 5.1, a stop or natural crash (including memory/CPU evidence) deciding, needs no such
fact. `RootExited.memory_limit` must be a boolean on every exit; true on
`Stopped(n)` is valid and does not replace that stop or decide again. Items 1
and 6 are unchanged: `cpu_limit` is required nullable, its signal must
match the root's signalled status and it must be null for stopped/exited
roots; the producer enforces installation/threshold under E §7.2. Only a
planned follow-up checker that never started
gets `CheckerSkipped` (`Cancelled` before `NotEligible`).

0. **Validate.** Any invariant violated → `internal_policy_error` (reported
   with the record; never success).
1. **Infrastructure.** An `Infrastructure` fact → `infrastructure`.
2. **Earliest decisive fact** `d` (smallest `decision_pos`).
3. **Arbitrate `d` against cancellation**: `CancelRequested` before `d`
   → `cancelled`; otherwise `d`'s verdict.
4. **No decisive fact.**
   - `CancelRequested` exists: the `AuthorityComplete` result if
     **execution complete** (every role required by the mode started, its
     root `Natural`, S with exit 0 or normalised) and `AuthorityComplete`
     both have positions before it; otherwise `cancelled` (completion of
     judging alone does not protect a still-running S).
   - Else the `AuthorityComplete` result (`Passed` → OK; `Failed` → WA/PE;
     `Scored` → score).

No finalized run summary is consulted or reconciled after reduction; all
memory and CPU decisions are facts in this closed input.

**Completeness** (why step 4 needs no catch-all): with no
`Infrastructure`, no decisive fact and no `CancelRequested`, the record has
no `Teardown` stop (contract item 3) and no other stop (all decisive), so
every started root is `Natural`; no role is `NotStarted` (infrastructure or
cancel); S has `memory_limit: false`, `cpu_limit: null` and exited 0 or
normalised (else memory/CPU/RE); each judge has `memory_limit: false`,
`cpu_limit: null` and exited with a
non-crash status (else decisive), so its `ValidationDone` came from rule
5.3 or 5.4, and being non-decisive it is `Ok`, with I's result `Passed` or
`Scored` (I's rejection is decisive). Mode `interactor`: contract item 7
requires `AuthorityComplete`. Checker modes: I's `Scored` would be
`Failed(ProtocolUnsupported)` (§6.3), so I is `Ok(Passed)`; item 6 makes the
checker eligible, so it started; by the same argument its `ValidationDone`
is `Ok(r)`, and item 7 requires `AuthorityComplete`. Cleanups: judges
`Confirmed` (rule 5.3 is decisive), S `Confirmed` or `Unverified` (E §6.4:
`Incomplete` is infrastructure). Hence the second branch of step 4 always
has its `AuthorityComplete`. With `CancelRequested`, both branches are
total. The verdict `checking_interrupted` is unreachable: a judge stopped
by teardown always follows a decisive fact, a cancellation or
infrastructure, which decide instead.

**Coverage** (valid records):

| Event record | Decided by | Verdict |
|---|---|---|
| I hits its own deadline, dialogue cap or memory limit | step 2 | `CheckerFailed{Crashed}` |
| S hits a limit; I subsequently accepts | step 2, S `OwnLimit` (earlier) | TLE/OLE/MLE |
| S hits wall and dialogue cap in one wakeup | contract item 2: `OwnLimit(Wall)` recorded | TLE |
| S exits nonzero; I then stopped by teardown | step 2, S natural crash; I `NotRead` | RE |
| S exits 0; I exceeds the peer allowance | step 2 | `CheckerFailed{Crashed}` |
| Both exit 0; follow-up checker WA | step 4, `AuthorityComplete{Failed}` | WA |
| Both exit 0; follow-up checker fails / times out | step 2 | `CheckerFailed` |
| Follow-up checker cannot be created | step 1 | `infrastructure` |
| I rejects; checker skipped (`NotEligible`) | step 2, I rejection | WA |
| `CancelRequested` before S's own-limit stop | step 3 | `cancelled` |
| Cancel before the checker starts | `CheckerSkipped{Cancelled}`, step 4 | `cancelled` |
| I scores; S independently crashes | step 2, S natural crash | RE (score kept as evidence) |
| I accepts; S dies of permitted early-close SIGPIPE | normalised (§6.5), step 4 | OK |
| Idleness fires, no S-owned limit | step 2 | `idle` |
| S times out; I then exits naturally on EOF with WA | step 2, S `OwnLimit` (earlier) | TLE |
| S crashes; I then reports WA on EOF | step 2, S natural crash | RE |
| I rejects; S then dies writing (SIGPIPE) | step 2, I rejection | WA |
| I fails to start (spawn error) | step 1 (E §6.4) | `infrastructure` |
| I crashes and its cleanup is `Unverified` | step 2, I crash (rule 5.1) | `CheckerFailed{Crashed}` |
| I exits normally, cleanup `Unverified` | step 2, `ValidationDone{I, Unverified}` | `Unchecked{CheckingUnverified}` |
| Cancel after I accepted, mode `checker`, before the checker finished | step 4, execution not complete | `cancelled` |
| Cancel after the follow-up checker's validated WA, execution complete | step 4 | WA |
| Cancel while S still runs after I accepted (mode `interactor`) | step 4, execution not complete | `cancelled` |
| I report exit 0 + `wrong-answer` | step 2, `ValidationDone{I, Failed(ReportInvalid)}` | `CheckerFailed{ReportInvalid}` |
| Follow-up checker exits 3 with a valid `fail` report | step 2, `ValidationDone{checker, Failed(DeclaredFail)}` | `CheckerFailed{DeclaredFail}` |

**Reducer tests (initial feature release):** table-driven, one test per row of the decisive
and coverage tables; every adjacent pair of the same-wakeup order;
`decision_pos` attribution of late-read reports; every rule of contract item
5; cancellation before and after `d`, before and after execution completion
and `AuthorityComplete`, in every mode; every `CheckerFailClass`; points
under pass/fail. **Property tests:** records generated from the emission
contract (all interleavings of a small model) never reach step 0's verdict
and always end in a defined verdict; mutated records violating one
invariant always stop at step 0; no success without `AuthorityComplete`; the
fact count and serialized size stay within the §6.1 bound.

### 6.3 Checking authority

`checking` is required for interactive problems (no default):

| Mode | I may | Follow-up checker | Accepts | Scores |
|---|---|---|---|---|
| `interactor` | reject, accept, score | not allowed (config error if given) | I | I |
| `checker` | reject (protocol violations); its `Passed` means "collected" | mandatory | checker | checker |
| `interactor+checker` | reject; must `Passed` | mandatory | both | checker |

An I result outside its row (a score under `checker` or
`interactor+checker`, any score under pass/fail) is
`CheckerFailed{ProtocolUnsupported}`, attributed to I's exit. "Mandatory
checker" means: it runs on every execution that is otherwise eligible and not
already decided by §6.2 step 2. The `checker` and `interactor+checker`
modes reduce identically; they differ in the author's semantic contract
(whether I's `Passed` means "collected" or "accepted").

### 6.4 `tout` and the follow-up checker

- `tout` is a fresh empty file created by cpf per session.
- Authoritative checking requires I's containment cleanup `Confirmed`
  (E §4.4), so no surviving writer can change `tout` while it is read.
  Rule 5.1 applies first: a stopped judge or natural memory/CPU-limit exit is
  `NotRead`, with its stop/exit decisive as specified there. Otherwise with
  `Unverified` the verdict is `Unchecked{CheckingUnverified}` (§6.1 rule 5.3);
  an optional diagnostic checker run is evidence, never OK.
- Missing `tout` (deleted by I) or larger than its cap →
  `CheckerFailed{ArtefactInvalid}` attributed to I.
- The follow-up checker runs through **its own profile** (§2.1:
  `checker <input> <tout> <answer> <report> -appes`; §2.2 for `simple`),
  with `tout` in the output position.
- Input, answer, `tout`, both reports and both stderr are kept for failures.

### 6.5 SIGPIPE and broken pipes

- Unix `SIGPIPE`/`EPIPE` and Windows `ERROR_BROKEN_PIPE`/`ERROR_NO_DATA`
  happen inside the child; cpf sees only the exit status. A `SIGPIPE` death
  is recognisable; an `EPIPE` turned into exit 1, or any Windows exit code,
  is not, and cpf does not pretend otherwise.
- **Normalisation:** an S death by `SIGPIPE` whose `RootExited` comes after
  I's `RootExited`, with S's `memory_limit: false`, where I's result is
  `Passed`/`Scored` and the problem declares `early_reader_close = true`, is treated as exit 0. In every other
  case it is an ordinary signal (RE if decisive).
- After a valid rejection, a later SIGPIPE is secondary (step 2 ordering).
- cpf ignores `SIGPIPE` itself; children start with the default disposition
  (Rust resets it on spawn; verified by connected-run tests).

### 6.6 Display policy

Raw results (including PE) are always kept. Display profiles: `cpf`
(default; PE shown as PE) and `judge-cf` (PE shown as WA). Display never
changes the stored result.

## 7. Seeds, reruns and adaptive interactors

- **Seeds**: separate seeds per role, drawn per session from the OS random
  source (a seeded rerun supplies the recorded ones instead), all recorded
  as decimal `u64` (C §9.1.6).
  - Generator: **always** `gen <seed>` as argv; this is the stress contract
    (design §6.5), not opt-in.
  - Interactor and solution: opt-in by environment, `CPF_SEED_INTERACTOR`,
    `CPF_SEED_SOLUTION`, each only to its role and only when declared: the
    interactor's spec has `seed = "env"`, the solution's seed is declared
    by `[check.interactive] solution_seed = "env"` (C §9.1.6). An argv seed is allowed only for a declared **wrapper**
    that removes it before testlib registration (stock `registerInteraction`
    rejects extra arguments). Undeclared → no seed, and the report
    says the session is not seed-controlled for that role.
- **Recorded per session:** effective argv and environment, asset and answer
  hashes, executable identities (E §2 digest), mode, limits, seeds.
- **Seeded rerun** runs S and I again with the same seeds and reports
  whether the failure class reproduced; it is not a determinism promise.
- **Solution-side transcript playback** (E §9b) is a diagnostic heuristic.
  Complete format-2 traces only: feed each recorded I→S forwarded prefix
  after S has produced its recorded observed-byte gate, in event order;
  reproduce actual recorded destination closes, after preceding forwarded
  prefixes, including output drained after I exit. Compare all observed
  S bytes with the recorded S read stream. `--eager` removes gates and feeds
  forwarded input as fast as backpressure permits. Outcomes are `matched`,
  `diverged`, `premature_eof`, `extra_output`, `stalled`, with ordinary S
  termination reported independently. No I/checker runs; byte matching
  gives no acceptance, defect-identity or timing claim. Test sources accept `<job>/<test-id>` only with
  exactly one candidate session for that test before eligibility filtering;
  repeated occurrences refuse with 7 and list S run ids.
  `<job>/<run-id>` selects one S occurrence.
  The report records its run id (C §9.6, report §4.16).
- **Interactor-side transcript playback** (`cpf interactor-test
  --replay-transcript SOURCE [--eager]`, E §9b.3) builds current I alone,
  feeds recorded S→I forwards gated by preceding I-output reads, and
  compares I stdout, termination and its exit/APPES own judge result.
  Frozen recorded input/answer are required (answer may be absent for none).
  It uses schema-2 job reports (§4.17), empty tests, and the same diagnostic
  heuristic claim. Exit 0 requires all three comparisons to match.
- **Adaptive correctness** is the author's contract, documented in the
  problem's `interactor.md` template: the adversary stays within the allowed
  response space, and the acceptance rule is stated (including "the dialogue
  uniquely determines the answer" where required). cpf does not verify it;
  `cpf interactor-test` runs I against declared known-good and known-bad
  solutions (initial feature release). Passing it does not prove the invariant.

## 8. Interactive stress

- Each solution (candidate, reference) runs in its own session with the same
  generated input and interactor seed; transcripts are never compared.
- **Single reference success predicate**: the reference session's
  verdict is OK, or a score equal to the full scale `S`.
- **Outcome class per iteration**, by precedence (the first matching class):
  1. *infrastructure*: a generator or validator run with class
     `infrastructure`, or either session `infrastructure` or
     `internal_policy_error`;
  2. *cancelled*: a generator or validator run cancelled, cancellation
     before the iteration's first admission, or either session `cancelled`;
  3. *generator / validator failure*: before any session;
  4. *judge failure*: either session `CheckerFailed{…}` (including a
     judging role's memory stop, natural memory exit or CPU-limit exit) or `Unchecked{…}`;
  5. *oracle failure*: the reference fails the success predicate (any
     S-side verdict, including `memory_limit` and `cpu_time_limit`);
  6. *candidate failure*: the candidate verdict is WA, PE, RE, TLE, OLE,
     `memory_limit`, `cpu_time_limit`, `session_limit`, `idle`, or a score below the declared
     threshold;
  7. *pass*: otherwise.
  Every terminal verdict maps to exactly one class. Only candidate failures
  are reported as bugs in the solution (exact rows: stress contract §4.2).
  Classes 3–6 are failing iterations,
  saved with all seeds under the caps of design §6.5 (the stress contract
  splits class 3 into generator and validator failures); an
  infrastructure or cancelled iteration is never saved and stops the job.
- Interactive stress needs `answer = "none"` (a generator writes no
  answer) and a reference solution.
- Query-count and similar metrics are deferred until a typed metric schema
  exists.
- Shrinking uses the stress contract §8.1 ascending schedule after saving
  the original candidate failure: start at min, then `min(M − 1, 2 × previous)`
  (M is the original max). If min ≥ M, schedule nothing. Sizes strictly
  increase and remain below M, stopping before a next size ≤ the previous
  size or ≥ M. Stop doubling at the first matching size; then try up to
  8 evenly spaced sizes between the last all-seed passing size and that
  match, ascending, stopping refinement at its first match. At each size,
  try the original seed then up to `shrink_seeds` extra seeds (default 8);
  stop seeds immediately on a match and advance to refinement/the next
  scheduled size, or finish if none remains. Each attempt uses
  fresh generated input, validator, brute and judges, with derived role seeds
  recorded. Same candidate verdict (below threshold for scored) is the
  predicate; it is not a claim of the same defect. Transcripts are never
  edited; passing attempts do not exclude smaller scheduled sizes.
- Two-pass `checker_run1 = true` requires a main or named checker used by
  an enabled test for catalog judging. Stress instead validates against
  its effective main judge (stress §3), which must be a checker; catalog
  tests and named overrides do not participate in that validation.

## 9. Capability matrix

| Shape | Initial feature release | Later | Refused |
|---|---|---|---|
| Batch, checker (`testlib`, `simple`) | ✓ | | |
| Batch, scored | ✓ (`sum`, `min`, `groups` with dependencies) | | |
| Batch, per-test comparator/named checker | ✓ (C §9.1.5) | | |
| Interactive, one session per test | ✓ | | |
| Interactive, scored | ✓ (§6.3) | | |
| File-based I/O, batch S (declared names in the run's own directory; `cpf test` only, not stress) | ✓ | stress | |
| File-based I/O for S in an interactive problem | | | ✓ |
| Output-only (captured file set, compare/checker, scoring) | ✓ (C §9.4) | | |
| Multi-case persistent session | supported by the S2b contract (E §9a.1; report §4.17.1) | implementation checkpoint 7: CLI admission, validator settlement, recorded-seed reruns, format-3 recording/interactor playback, human output and History/transcript views implemented; active Live positions and native verification pending | |
| Two-pass run-twice (`CPF_RUN`, optional bridge) | ✓ test and submission artifact testing (C §9.7) | stress | raw run, interactor-test, stress until implemented |
| Multi-party (manager + several S) | | | ✓ until designed |
| Grader-linked, extra sources | ✓ as `batch` with file roles (`support_files`, `solution_files`, problem `entry`; configuration contract §6.2) when the local grader is one ordinary program | callbacks per language, interface-aware stubs | |
| Solution-side byte-stream playback (`--eager` optional) | ✓ diagnostic heuristic (E §9b) | protocol-aware tooling | |
| Interactor-side transcript playback | ✓ diagnostic heuristic (E §9b.3; report schema 2) | protocol-aware tooling | |
| Kattis validators, DMOJ checkers | | adapters (§2.4) | |

Refused shapes are rejected when the problem is loaded (design §4.1);
shapes marked "Later" are refused explicitly in this version, never run
as something else. Every shape that starts processes runs on Linux and
macOS; Windows refuses it before admission until its supervisor exists.

## 10. Configuration sketch (configuration contract owns the schema)

Batch problem with a checker:

```toml
[check]                                # problem.toml
kind = "checker"                       # "compare" (default) | "checker" | "interactive"
checker = { sources = ["checker.cpp"], language = "cpp", profile = "testlib" }
answer = "file"                        # "file" | "none"
scoring = "pass_fail"                  # | { points = true, scale = 100, aggregation = "sum" }
```

Interactive (one valid example per checking mode):

```toml
[check]
kind = "interactive"
# checker = { sources = ["checker.cpp"], language = "cpp", profile = "testlib" }  # only with "checker" / "interactor+checker"
[check.interactive]
interactor = { sources = ["interactor.cpp"], language = "cpp", profile = "testlib", seed = "env" }
checking = "interactor"                # | "checker" | "interactor+checker" (then the checker line is required)
mode = "relay"                         # | "direct"
idle_s = 0                             # 0 = watchdog off
early_reader_close = false
interactor_allowance_s = 1.0
peer_allowance_s = 1.0
```

`kind` selects exactly one of comparator, checker, interactive. A `checker`
with `checking = "interactor"` is an error; `checking = "checker"` or
`"interactor+checker"` without a `checker` is an error.

## 11. Connected-run scope and regression fixtures

The connected-run supervisor implements §5 and the execution facts of the
session event record (the facts marked supervisor in §6.1, emission contract
items 1–4 and 8, the stop coalescing and the bound); the initial feature
release adds the judge facts (`ValidationDone`, `CheckerSkipped`,
`AuthorityComplete`, items 5–7). The supervisor asserts **event and provenance
traces only**: `seq` order, stop causes, provenance, byte counts, transcript
contents, timings. It never asserts a judging verdict. Required fixtures
must pass on Linux, macOS and Windows. The Windows half waits for the
Windows supervisor, which is parked: until it lands the fixtures run on
Linux and macOS, and Windows refuses connected runs before admission, so
no Windows result is claimed.

1. S exceeds its wall deadline: `StopRequested{S, OwnLimit(wall)}` comes
   first; I's later exit may be `Natural` (it saw EOF) or `Stopped` (teardown):
   both are accepted, and the fixture asserts only the order.
2. I exits first; S then dies writing: I's `RootExited` precedes S's. Unix:
   S `SIGPIPE`. Windows: a platform-specific fixture where S's write fails
   with `ERROR_NO_DATA`/`ERROR_BROKEN_PIPE` and S exits with a chosen code.
3. Half-close while alive: S closes stdout and keeps running; I sees EOF,
   direction `HalfClosed`.
4. Draining destination: S writes then exits; I receives every byte within
   the peer allowance.
5. Slow destination: I stops reading; S writes more than queue + pipe
   capacity and blocks; the session deadline (set short in the fixture) ends
   it; `delivery_incomplete.bytes` = observed − forwarded exactly, unread pipe
   contents `unknown`.
6. Inherited handle: a descendant of S keeps stdout; EOF delayed, bounded by
   the peer allowance and termination.
7. Simultaneous large writes before reading: a real deadlock, ended by the
   **earliest applicable limit** (with defaults, S's wall deadline, which
   precedes the session deadline); both directions reported blocked.
8. stderr flood from S and I; forwarding unaffected.
9. Transcript queue full: forwarding continues; gaps coalesced (§5.4).
10. Permanent transcript write failure: `transcript: failed` in run status;
    forwarding unaffected.
11. Partial-write cancellation: cancel while a forward is partially written;
    the transcript records the forwarded prefix exactly.
12. Metadata saturation: 10⁵ one-byte exchanges exceed the transcript record
    cap; memory stays bounded, gaps coalesced.
13. Simultaneous exits with queued data in both directions: the order of
    §5.6 holds (allowance, then drain ≤ 500 ms, then descendant termination),
    `delivery_incomplete` recorded where the destination did not read.
14. Peer-allowance expiry, both directions: I exits and S keeps running, and
    vice versa; `StopRequested{late role, PeerAllowanceExpired}`.
15. Cancellation during a blocked forward: bounded shutdown (E §10.1).
16. Same-wakeup ordering: injected simultaneous exit and timer facts get
    `obs_seq` by the §6.1 selection rule; two triggers for one role in
    one wakeup use the single total order in §6.1, including memory,
    cancellation and each interactive trigger; only the winning stop is
    recorded. Inject PID reuse and incomplete samples as in E §10.4. A
    Linux exit 0 after child OOM records memory evidence before peer
    teardown, with no synthetic own-limit stop.
17. Echo-interactor latency benchmark (10⁵ tiny exchanges), both modes;
    numbers recorded, no threshold.
18. Leak checks over repeated sessions (E §10.2).

## 12. Judging and stress features of the first useful release

Testlib profile and header pinning, staged validation; `simple` and validator
profiles; answers; scores; authority modes and `tout`; reducer with its tests;
display profiles; seeded rerun; `cpf interactor-test`; batch and interactive
stress; file-based I/O for batch solutions. Their contracts are the
configuration contract §9, the execution contract §§2.1, 5.6, the report
contract §§2.11–2.14 and the stress contract. Judged jobs are bounded (at
most 1 000 judged tests per job, and no plan whose report reservation would
exceed 272 MiB), so a report always fits the space reserved for it.

Subtasks with dependencies, per-test batch checker overrides, pids and CPU
limits are in this release (C §§7, 9.1.5; report §§2.12–2.13). Output-only,
two-pass run-twice with bridge, solution-side transcript playback and bounded
stress shrinking have schema-1 contracts (C §§9.3–9.7, E §§2.2–2.3, 9b,
report §§2.16–2.17, 4.16, stress §§8.1–8.2). Interactor-side playback uses
job-report schema 2 (report §4.17). Persistent multi-case support is specified in E §9a.1; the implementation gate
and remaining work are documented there. Stress of file-based I/O
problems is not in this release and is refused.

## 13. Design caveats and rationale

PE stays PE by default (Codeforces mapping is an opt-in display profile);
the watchdog counts successful forwarding writes, not peer reads (§5.7);
S's wall deadline is not compensated for waiting on I; adaptive-interactor
invariants are not verified, and `interactor-test` is a check; multi-party
interaction and persistent sessions are refused; seeded reruns and
solution-side transcript playback have distinct, explicitly limited claims. The reducer decides by first
decisive fact instead of inferring causality. Custom builds of prebuilt
testlib binaries are a declared-provenance restriction, not detected.

A role that cannot start is `infrastructure`, as E §6.4 requires for every
run. A separate `not_started` verdict or `CheckerFailed{Startup}` would
contradict that rule and be unreachable behind step 1. A
`checking_interrupted` verdict would also be unreachable (§6.2 completeness):
a judge stopped by teardown follows a decisive fact, cancellation or
infrastructure. Decisive facts have distinct positions, so a decision tie
order is unnecessary.
