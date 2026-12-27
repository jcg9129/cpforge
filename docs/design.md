# cpforge: design v2

Status: v2 draft. Name **cpforge**, command `cpf`.

## 1. Goal and non-goals

A self-contained, cross-platform Rust CLI (and later a TUI) that manages the
loop of solving contest problems: fetch problems and their sample tests, keep
them on disk, build and run solutions against them under limits, check the
results honestly, stress-test, switch between problems and contests, and
prepare the files to submit.

The CLI foundation includes a minimal `cpf doctor` (config validation, toolchain
discovery, which limits and measurements this machine can enforce).

"Self-contained" means **fetching and orchestration need
only `cpf`**: no browser, browser extension, Python or helper daemon. Users
still install their compilers and whatever tools their own configured commands
call.

Non-goals: automatic submission, storing judge passwords, executing untrusted
code safely (the runner supervises the user's own programs; it is not a
sandbox), redistributing statements, judge-equivalent timing.

## 2. Principles

- **Plain files, explicit ownership.** Everything is ordinary files a user can
  edit. Downloaded content and user content are distinguishable, and the tool
  never silently overwrites user content (§4.3).
- **Honest results.** A report names what was run, how it was compared, and
  what was measured and how. Anything not checked is *unchecked*, never OK
  (§6).
- **Config for ordinary workflows.** Ordinary build/run workflows are pure
  configuration; specialised language or judge integrations may need code. The claim is tested early with an interpreted language and a language
  whose output is not one native executable.
- **One job engine.** Every operation that runs processes is a cancellable job
  with structured events and a final report; CLI and TUI both consume it.
- **Polite, conservative fetching.** Per-host limits, `Retry-After`, no
  retrying through challenges, throttling shared across concurrent `cpf`
  processes. Courtesy policy, not a claim of permission.

## 3. Delivery milestones

1. **CLI foundation.** Manual problems and tests, C++ build and run, reliable
   cancellation and timeouts, output caps, comparators, structured reports,
   safe file updates, `cpf` config and custom commands (`cpf cmd <name>`).
2. **First useful release.** AtCoder, CSES, Codeforces, Kattis, yukicoder, DMOJ, HUSC, Timus, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, USACO, Baekjoon, SPOJ, Eolymp, oj.uz, QOJ, Universal Cup, UOJ, Library Checker and Project Euler adapters (public
   problems; AtCoder/CSES/Codeforces/yukicoder/Universal Cup contests; CSES problemset sections;
   Codeforces HTML gyms; Kattis, DMOJ, HUSC, Timus, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, Baekjoon and SPOJ statement HTML; QOJ, Universal Cup and UOJ metadata and sample ZIPs; Library Checker REST and bucket; Eolymp Flight JSON and raw sample files; oj.uz page metadata and optional plain sample ZIPs;
   Project Euler answer-only metadata), simple
   and testlib checkers and validators, scores, **interactive problems with
   adaptive interactors** (protocol in `design-checkers.md`), file-based
   I/O for batch problems, subtask scoring with dependencies, per-test batch
   checker overrides, local pids/CPU limits, seeded stress with saved failures and replay,
   submission artifacts (source copy; an optional generic `submit` stage
   such as `distill`), tags/status/notes with search, and conservative
   archive snapshots with quarantine and restore (§7a), if their crash and
   conflict tests pass. Operations that start processes (judging, stress,
   the `submit` stage) run on Linux and macOS and are refused on Windows
   until the Windows supervisor exists; fetching, organisation, source-copy
   submission and archiving need no process and work on all three. A
   draft pre-release comes first, once fetching and batch checkers work on
   Linux and macOS; its report schema already holds every variant of the
   release, including opt-in build cache, output-only file sets, bounded
   size-guided stress shrinking, diagnostic solution/interactor transcript playback
   and two-pass run-twice. Their combined schema-1 contracts are configuration
   §§9.3–9.7 and report §4.16. Persistent multi-case configuration and checked
   budget planning are accepted; the shared driver, judge adapter and schema-2
   membership codec, CLI admission, recorded-seed reruns, format-3 recording and
   interactor playback are implemented, along with human output and
   History/transcript views. Active Live positions and native verification
   remain pending (configuration §9.1.1). `cpf test --jobs N`
   opts into up to four concurrent test groups without changing schema 1.
3. **TUI** over the same job API: problem navigation, tests, bounded logs,
   diff, cancellation, stress status.
4. **Incremental adapters**, each when its access and parser coverage are
   demonstrated with fixtures. Szkopuł records PDF statements without samples
   and extracts samples from inline HTML.
   QOJ contests require login and stay unsupported. Universal Cup uses public
   dashboards and shared contest selection. UOJ contests and multi-file/scored
   submissions remain later work.
5. **Separate later projects:** full test generation,
   editor RPC and clients, hardened isolation, automatic submission.

## 4. Workspace

### 4.1 Identity

Separate records, all TOML:

- **Problem:** canonical identity `<site>:<site-native id>` (e.g.
  `cses:1068`, `atcoder:abc400_a`, `timus:1000`), source URL, title, published
  limits, kind (batch, answer-only, interactive, multi-file; unsupported kinds
  are recorded and refused, not guessed).
- **Contest membership:** contest id, label (`A`), order, contextual
  overrides (limits can differ per contest).
- **Solution target:** language, source files, build profile.
- **Tests:** explicit entries with provenance (§4.2).

Directory names are derived from sanitised identifiers, never from titles or
unchecked remote strings; case-insensitive collisions are detected.

```
<workspace>/
  cpforge.toml                     # workspace config, schema version
  .cpforge/
    state.toml                  # current selection, history
    tabs.toml                   # ordered work tabs and current position (version 1)
    lock                        # workspace lock for mutating operations
    cache/                      # HTTP cache (conditional requests); deletable
    runs/<job-id>/              # per-run work dirs, outputs, reports (pruned)
    fetch/<problem>/            # fetch journal, history and status (§4.3)
    submit/<problem>/           # submission versions and `current` (§6.7)
    archive/ quarantine/        # archive transactions, displaced files (§7a)
  problems/cses-1068/
    problem.toml                # identity, url, limits, kind, checker, tags, status
    tests.toml                  # explicit test list (§4.2)
    tests/ sample-1.in sample-1.ans custom-1.in
    main.cpp                    # solution (from the language template)
    notes.md                    # optional (§7a)
    stress/ gen.cpp brute.cpp   # optional; stress/failures/ holds saved failures
  contests/atcoder-abc400/contest.toml   # membership: labels -> problem ids
```

Problems live once under `problems/`; contests reference them, so a problem in
several contests is one directory. The complete list of tool-owned trees is
in `design-workspace.md` §2.1.

### 4.2 Tests

`tests.toml` lists each test: input path, optional answer path, origin
(`sample`, `custom`, `stress`, `imported`), enabled flag, and for
downloaded tests a `download` record (the input and answer hashes at
download time, the upstream ordinal and the fetch transaction that
published them; storage contract §8.1). Optional `group` assigns a subtask;
optional `check` overrides the batch test's comparator or selects a named
checker (configuration contract §9.1.5). Interactive overrides are refused;
stress ignores overrides/groups and uses the problem's own judge.
Filename discovery (`*.in` with sibling `*.ans`) is read-only: such files
are listed as unregistered and become tests only through `cpf test register`
(storage contract §8.1), so a half-finished `test add` never turns into a
runnable test; an absent answer and an empty answer are different. `.ans` is the
reference answer, `.out` a produced output.

### 4.3 Fetch and update safety

Fetch never modifies or deletes a test file. Test files are ordinary files
that users edit, and editors do not honour cpf's lock, so the only safe
update is to publish new files beside the old ones and change which files
the catalog names. An update is therefore a **catalog commit with a fetch
journal** (storage contract §5.8), not a switch between generation
directories:

- The network phase runs without the workspace lock, into a leased
  download area, and records what it saw (catalog, file hashes,
  `problem.toml`). Under the lock, fetch revalidates that base; this is the
  point where a local edit is observed.
- It writes an intent journal, publishes the new files no-clobber, commits
  the `tests.toml` edit, then the `problem.toml` tool fields, then a
  history record and the status. A crash leaves a journal that recovery
  rolls forward or abandons; readers meanwhile use the committed catalog
  and report the fetch as incomplete.
- A sample is an (input, answer) pair. An unedited pair whose upstream
  changed is published under revision names and replaces the catalog
  entry; the old files stay as superseded downloads. An edited pair (either
  file) is kept, and the upstream pair is published beside it as an
  unregistered revision pair and reported. A user-disabled sample stays
  disabled. Matching is conservative: renumbering, permutations or any
  ambiguity is a conflict, and nothing is registered. A refetch with zero
  samples keeps the existing set; a sample removed upstream is reported
  and disabled only on request.
- Each committed fetch leaves a history record listing every file it
  published with its hash and role. The record, not a file name, decides
  whether a file is a tool download or user content (`design-workspace.md`
  §2.2), and it travels with the problem into an archive, so the upstream
  version of a conflicting sample never depends on the disposable HTTP
  cache.

The remaining race is stated rather than hidden: an editor save between
fetch's last rehash and the catalog rename is not detected. No file is
modified or deleted, but the catalog then names the upstream revision and
`status` reports the old pair as edited. The guarantee covers process
crashes; power-loss durability is best-effort per filesystem. Last
successful metadata is kept apart from the latest fetch status. Mutating
operations take the workspace lock; files carry a schema version.

### 4.4 Current selection

The "staging area" is a default selection, not authority over running jobs.
A job resolves its problem once at start: `--problem` → the problem containing
the current directory → the saved current selection. `cpf current --path`
is the stable interface for shells and editors; an optional `current`
symlink/junction is off by default.

## 5. Configuration and commands

### 5.1 Layers

User config (`~/.config/cpforge/config.toml`; `%APPDATA%\cpforge\config.toml`) →
workspace `cpforge.toml` → problem keys. Arrays replace on merge; inherited hooks
can be disabled explicitly. Unknown keys and unknown placeholders are errors
before anything runs. Relative paths resolve against the file that defines
them; platform overrides (`[languages.cpp.windows]`); environment is
inherited minus an explicit `env_remove`, plus `env`. Per-problem language
selection is part of the core target model.

### 5.2 Languages and execution specs

```toml
[languages.cpp]
extensions = ["cpp", "cc"]
template = { path = "~/cp/template.cpp" }        # ~ expanded only in path fields
sources = ["main.cpp"]
[languages.cpp.build]
argv = ["g++", "-std=gnu++23", "-O2", "-Wall", "{sources}", "-o", "{artifact}"]
deadline_s = 60
[languages.cpp.run]
argv = ["{artifact}"]
[languages.cpp.profiles.debug.build]
argv = ["g++", "-std=gnu++23", "-g", "-fsanitize=address,undefined", "{sources}", "-o", "{artifact}"]
[languages.cpp.submit]
argv = ["distill", "--judge", "{judge}", "-o", "{submit_file}", "g++", "{sources}"]
version = { argv = ["distill", "--version"], expect = "^distill 1\\." }   # optional; pins the tool
[languages.python.run]                       # interpreted: no build step
argv = ["python3", "{sources}"]
```

An execution spec has `argv`, `cwd`, `env`, stdin/stdout routing, a
deadline, and declared artifacts. No shell unless `shell = { interpreter =
["bash", "-c"] }` is given explicitly. `{sources}` expands to several
arguments and is only allowed as a whole argv element; literal braces are
`{{`/`}}`. The CLI foundation must demonstrate a configuration-only multi-artifact
workflow (Java: several class files, entry point) besides Python.

### 5.3 Custom commands and hooks

`cpf cmd <name>` runs `[commands.<name>]` (namespaced so new built-ins cannot
collide). Optional `for_each_test = true` with first-class stdin routing from
the test input, and a built-in `repeat = N` for simple benchmarking instead of
delegating to other tools' shell parsing. Hooks (`on_switch`, `after_test`, …)
are opt-in; reading config, listing and fetching never execute hooks, since
workspace config is executable code.

### 5.4 Answer-only problems (Project Euler)

Project Euler is supported as answer-only metadata through the existing
`output_only` problem kind. A result is a single value; no program is judged.
Fetching creates no sample tests and warns `no_samples`; time and memory
limits are unavailable without warnings. Add local tests and answer artifacts
manually to use the output-only workflow. Images and linked data files are
never downloaded. Coverage is synthetic: the site returned a Security
Verification challenge, including for robots.txt.

## 6. Running and checking

### 6.1 Result model

Each run records separately:

- **Execution:** exited(code) / signalled / wall deadline exceeded / output
  limit exceeded / cancelled / spawn failed.
- **Checking:** passed / failed / unchecked / checker failed / unsupported.
- **Measurements:** each with metric name, unit, scope and method (for
  example "peak RSS via wait4, process tree: no"); unsupported metrics are
  `null` with a reason.
- **Evidence:** comparator and its settings, checker identity, test origin,
  build identity.

Summaries may use familiar labels (OK, WA, TLE, RE), but never claim more
than the record: no answer and no checker is *unchecked*; no tests is not a
pass; a killed process is not automatically MLE; a checker crash is not WA;
"passed 3 samples (token comparison)" never becomes "accepted". Published
judge limits and local enforcement limits are separate fields.

### 6.2 Supervisor

- Wall-clock deadline always. Unix: process group (plus a Linux cgroup
  when delegated) killed on timeout/cancellation, with a bounded pipe-drain
  shutdown; descendants that leave the group (setsid, daemonise) are a
  documented limitation outside cgroup runs. Windows: the process is
  created inside its Job Object (no spawn-then-assign race), kill-on-close.
  Inherited pipe handles cannot keep a run alive past the drain deadline.
- stdout/stderr drained concurrently and strictly capped (compiler and
  checker output too); retained run artifacts are capped; files a program
  writes itself are only monitored best-effort (no quota promise). The one
  exception is the declared output file of a file-based I/O problem, which
  cpf reads back under the stdout cap (a read bound, not a write quota;
  execution contract §5.6).
- Separate deadlines for build, run, checker, generator, brute and submit
  preparation; separate work directory per run (file-based I/O safe: the
  declared input is staged into the solution run's own directory and the
  output file collected from it; a shared working directory with file-based
  I/O is a configuration error).
- Memory: Linux keeps `wait4` peak RSS and optional `RLIMIT_AS` (address
  space). When delegated, cgroup v2 adds simultaneous charged peak memory
  (`memory.peak`) and optional `memory.max`; swap is disabled only when
  available and read back, otherwise explicitly `not_limited`. Interface
  probes select fallback and report why. Cgroup teardown covers descendants
  still in the subtree even after process-group escape. macOS reports the
  root lifetime peak physical footprint if the zombie read validates,
  otherwise a partial sampled root peak; optional sampled memory limits
  use the group footprint sum with a 10 ms target and unbounded overshoot.
  Neither mechanism is a sandbox. Windows keeps peak working set and Job
  Object commit limits. `memory_limit` (`MLE`) requires the evidence in
  execution contract §6.4; address-space failures keep ordinary outcomes.
  `cpf doctor` prints probed capabilities and reasons (execution §7.2).
- Linux `cgroup_pids` installs leaf `pids.max` in the same delegated owner
  lifecycle, counts threads too and records root-exit hits without a new
  verdict. A pids-only request continues with memory accounting disabled if
  optional memory setup fails; required ownership, containment and pids
  setup remain strict. `cpu_time` is integer seconds (RLIMIT_CPU soft=request,
  hard=request+1), per process, Linux and CI-validated macOS only. CPU-limit
  classification requires root SIGXCPU or non-cpf SIGKILL plus waited CPU ≥
  soft, recorded in RootExited; memory precedes CPU, then ordinary runtime
  errors, subject to first committed stops. An uncommitted wall trigger or
  later wall reconciliation cannot replace a qualifying natural CPU exit
  (execution contract §§6–7).
- Tests run sequentially by default (timing-sensitive). `cpf test --jobs N`
  is an invocation-only throughput mode (1–4); wall times may be inflated.
  Reports and result lines remain in plan order. Sanitizer profiles are diagnostic.

### 6.3 Comparators

`tokens` (default; ASCII whitespace, CRLF = LF, invalid bytes compared
exactly), `exact` (bytes), `lines` (trailing whitespace per line ignored),
`float { abs, rel }` (documented formula `|a-b| <= max(abs, rel*|b|)`, token
counts must match, integer tokens compared as integers, NaN/inf/non-numeric
defined in a table in the implementation spec before the CLI foundation is complete: mixed
integer/decimal tokens, overflow, signed zero, huge integers). Samples are
stored as produced by a documented extraction algorithm (sites contract §7:
UTF-8 only, HTML5 entity decoding, `<br>` and `<pre>` rules, line endings,
NBSP, and one LF appended to a non-empty sample that lacks a final LF);
nothing is trimmed afterwards, so leading and trailing blank lines and
spaces stay. Raw response provenance (URL, time, status, body hash) is
kept separately, in the fetch report and the disposable cache.

Aggregate result precedence puts any failure of cpf's own observation
first (infrastructure: a process that could not start, a supervisor error,
incomplete cleanup, lost capture), then cancellation, then the program's
own failures before checker failures, wrong answers, unchecked and pass,
so a result is never better than what was observed. The order and its
derivation are the execution contract §6.4 and the report contract §§2.7,
2.11–2.12. Checking still runs after an unsuccessful execution for
diagnostics, but a matching partial output never yields success. A requested
limit the platform cannot enforce is an error, never silently ignored.

### 6.4 Checkers

Checkers, validators and interactors are specified in `design-checkers.md`,
which supersedes the sketch this section used to hold; the configuration
contract §9.1 owns `[check]`. In outline:

- A judge is the user's own program, built from source inside the job or
  given as a prebuilt path (then its provenance is `declared`), never taken
  from fetched data.
- **`simple`:** `checker <input> <output> <answer>`, exit 0 = pass, 1 =
  wrong answer, anything else is a checker failure.
- **`testlib`:** the checker always receives a report path and `-appes`,
  and cpf decides from the exit code and the XML report together, for one
  pinned, tested header. Presentation errors stay distinct from wrong
  answers. Points are supported when the problem enables scoring, with
  `sum` or `min` aggregation; partial-correct codes and anything outside the
  profile are a checker failure, never mapped to pass or fail.
- Whether a test may be judged without an answer is a problem-level policy
  (`answer = "file" | "none"`), so an absent answer is never silently
  replaced by an empty one.

A checker failure is never a wrong answer or a zero score. The judges that
decided a result are part of the run fact, so `status` reports a checker
edit instead of calling the result unchanged.

### 6.5 Stress

`cpf stress` with an explicit seed contract (`gen <seed>`, seed = start +
iteration, never wrapping), a start seed (printed when drawn at random),
an iteration count and a wall-time budget (defaults 10 000 iterations or
60 s); optional input validator; independent results for generator,
validator, oracle (brute), judge and candidate. An iteration is classified
once, and only a candidate failure is reported as a bug in the solution.
On a failing iteration it saves input, outputs, stderr, seeds, command lines
and build identities; saved failures are promoted out of prunable run
directories into the problem's `stress/failures/` (they are user work,
never pruned). `cpf stress --replay <id>` reruns the saved input against
current sources, `--replay-binaries` against the preserved executables
(same OS and architecture), and `cpf test add --from-stress` turns a saved
failure into a test. Generator, validator, oracle and judge failures are
failing iterations and saved like candidate failures, within the same caps:
without `--keep-going` the first failing iteration stops the job; with it,
at most 20 failures per job are saved (and at most 256 MiB of preserved
programs, 64 MiB each), and later ones are only counted. An iteration that
ends in an infrastructure failure or a cancellation is never saved and
stops the job, because an observation cpf could not make reliably once is
likely to repeat. Replay is not a determinism promise for nondeterministic
programs. The brute's output becomes the iteration's answer only after exit
code 0, complete capture and successful validation; for constructive
problems a checker decides validity instead of comparing outputs.

A stress job keeps one live iteration and releases its resources before the
next is admitted, so its memory, files and slots stay bounded however many
iterations it runs; only counters grow. The exact lifecycle, outcome classes
and the saved-failure format are the stress contract. Opt-in shrinking
requires generator `{size}` and candidate failure: save the original first,
then an ascending schedule under separate 30 s / 64-attempt default budgets.
Double from min with `next = min(M − 1, 2 × previous)`, stopping before
next ≤ previous or next ≥ M; min ≥ M schedules nothing. Stop doubling at
the first matching size, then refine with up to 8 evenly spaced distinct
sizes strictly between the last all-seed passing size and that match,
ascending, stopping at the first refinement match (stress §8.1). Each size
tries the original seed then up to `shrink_seeds` extra seeds (default 8),
stopping further seeds immediately on a match. The best observed matching
verdict is ordered by size,
then input bytes; a passing size never excludes smaller ones. Replay uses
the committed shrunk result when present. It is not a minimiser; transcripts
are never edited. Stress of file-based I/O remains refused.

### 6.6 Builds

Builds run afresh by default. `[build] cache = true` or `--cache` opts in
to best-effort reuse for deterministic argv builds; `--no-cache` wins.
The versioned key covers captured paths/bytes/modes, composed stage/env,
OS/arch, resolved build-program digest, artefact declaration and user salt.
Eligible misses build at a stable per-key path. Hits are successful builds
with provenance and independently allocated build ids, copied and verified
into the job before use. Failed builds are never cached. Complete tree
manifests reject links/special files; locks pin copies against eviction.
S §6.6 specifies the full manifest schema, typed recipe slots, file modes
and complete tree entries with their validation bounds.
The workspace cache has a default 1 GiB LRU target, is pruned independently
of jobs, and has `cpf cache clear` plus doctor diagnostics (C §9.3, E §2.2,
S §6.6). Undeclared external headers, tools/configuration, time and host
state are outside the key; changing those requires bypass, clearing or salt.

Output-only (`kind = "output_only"`) captures an injective test-to-file
mapping, default `outputs/{test}.out`, before judges run. It never runs a
solution: missing is zero-credit WA, oversize is output rejection, I/O is
infrastructure. Sources are a file-set fingerprint including missing markers.
Local submit copies or packages that captured set through `{submit_dir}`
(C §9.4, submission §17).

Two-pass (`kind = "run_twice"`) runs fresh S processes with `CPF_RUN=1|2`.
Pass 1 output, optionally transformed by a declared testlib bridge judge,
feeds pass 2; final judging uses original input/answer and pass 2 output.
The first failing eligible stage decides, with independent limits and usage.
Stress uses the same shape separately for brute and candidate (C §9.7,
E §2.3, stress §8.2). `checker_run1 = true` requires a main or named
checker used by an enabled catalog test for catalog judging; stress instead
requires its effective main judge to be a checker, independent of catalog
tests/overrides (stress §3). File I/O and persistent sessions remain refused.
The current CLI implements this pipeline for test and submission artifact
testing; two-pass stress, including replay, refuses before admission with exit 7.

Solution-side transcript playback uses complete format-2 partial-forward
and close events to gate recorded I bytes on observed S byte counts; `--eager`
removes the gates. Byte matches and S termination are reported separately,
as a diagnostic heuristic, without an interactor or acceptance claim
(E §9b, report §4.16). Live relay drains I's pipe and queued output after
I exits, closing S stdin only after EOF and queue drainage within existing
teardown bounds. Format 2 records the actual close in order; playback
reproduces it. `<job>/<test-id>` requires exactly one candidate session for
that test, counting occurrences before eligibility checks; otherwise refuse
with 7 and list S run ids. `<job>/<run-id>` selects one occurrence by its
S run id, which the report source records (C §9.6).
`cpf interactor-test --replay-transcript SOURCE [--eager]` mirrors playback
against current I alone, selecting a test/I run or saved failure. It requires
frozen recorded input/answer, gates S forwards on preceding I reads and
compares I stdout, termination and its normal exit/APPES own judge result.
Schema-2 job reports carry side and judge comparison (§4.17); schema-1 jobs
remain readable with implicit solution playback. All three comparisons must
match for exit 0. Each replay uses fresh run paths (E §9b.3).

### 6.7 Submission artifacts

`cpf submit-prep` has a plain source-copy mode independent of any tool, and
a generic `submit` stage configured per language (for example cpp-distill)
as an option. It preserves the source and writes the submission artifact(s)
separately (a set, not one file), as an immutable version under
`.cpforge/submit/<problem>/` made current by one reference; `cpf status`
calls a submission stale when its sources changed, and `cpf clean` removes
versions that are no longer current. It prints the artifact's path and, for
a known site, the submit URL. Copying to the clipboard is opt-in
(`--copy`), and failure there never fails the command. The submission
contract has the exact rules; three points narrow the original promises:

- **Source copy is untested.** The copied files are the ones `cpf test`
  judged, so source copy builds and runs nothing and the version says
  `tested = false`; `status` shows the solution's own test result next to
  it.
- **The tool is pinned only when the stage declares a version probe.**
  Without one the version records the tool as `unpinned` and the report
  warns. A generic stage cannot know how an arbitrary tool reports its
  version.
- **A stage's artifact is tested by default, not always.** `test = false`
  in the submit table (for a tool whose output the target's stages cannot
  build) or `--no-test` skips the artifact test, and the version then says
  `tested = false` (submission contract §3.2).
- **The artifact test is isolated by location, not by observation.** When
  it runs, a stage's artifact is built and tested in a fresh directory outside the
  workspace holding only the artifact and the files it is provided with,
  with the accident guard on its operands. An absolute `#include` of a
  workspace file, an include path in the inherited environment or a
  wrapper is not detected, because cpf does not trace a compiler's file
  accesses.

The `submit` stage starts processes and is therefore refused on Windows for
now; source copy works on every platform.

## 7. Site adapters

Interface: `resolve(url) -> ProblemRef/ContestRef`, `fetch_problem`,
`fetch_contest`, each returning a result with data, per-field availability,
provenance (URL, time, HTTP status, content hash) and warnings, or a
classified failure. The classes (sites contract §8.3) keep apart what the
user must do differently: authentication required, challenge, rate limited
(with a retry time), not found, not available yet, unsupported, an
unrecognized page, parser failure, network, and an offline cache miss. A
recognized page without samples is a warning, not a failure. Capabilities
are per response, not per site. An adapter accepts a page only when it
positively recognizes it as a task page by its site-specific markers
(or validates Library Checker REST metadata and versioned asset hashes);
anything else (a login or challenge page, a redesign) is classified and
publishes nothing, which fails safe at the cost of blocking until the
adapter is fixed. Scraped data never becomes an executable command, a
trusted checker or interactor path, a comparator or any other judging
setting: a tolerance statement on a page is reported as a hint only.
Library Checker alone downloads its checker.cpp source as a file and prints
a [check] snippet to paste. QOJ, Universal Cup and UOJ read only sample files from their bounded
sample ZIPs; PDFs are never requested or parsed. Other attachment
contents are never parsed or written.

HTTP goes through one cpf dispatcher that performs every redirect, retry
and conditional request itself under a persistent per-host permit shared by
all `cpf` processes (spacing AtCoder, Codeforces, Kattis, yukicoder, DMOJ, HUSC, Timus, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, USACO, Luogu, Quera, Szkopuł, Baekjoon, SPOJ, Eolymp, oj.uz, QOJ, Universal Cup, UOJ, LibreOJ, each Eolymp wire host, each oj.uz wire host, each AOJ wire host and each Library Checker wire host 2 s, CSES 1 s, Project Euler 5 s, one request at a time
per host), honours `Retry-After`, persists cooldowns, never retries a
challenge, and bounds each invocation (200 requests, 15 minutes of network
time). A bulk selection is enumerated with one request and refused before
any member request above 50 problems. The cache is local and disposable;
`--offline` reads only the cache. The numbers and the outcome table are the
sites contract.

Initial feature release adapters:

- **AtCoder:** pick one statement language section (pages carry Japanese and
  English samples; a naive extractor duplicates tests): English, else
  Japanese with a warning, configurable. Pair numbered samples within it,
  parse limits, detect interactive tasks (no interactor is fetched); refuse
  unsupported task kinds. Contests are enumerated from their task list.
- **CSES:** the public problemset, one problem or a whole section, and
  public numbered contests through the shared contest machinery.
  Collections and login-only contests are not supported.
- **Codeforces:** best-effort public HTML problems, contests and HTML gyms,
  through the shared contest machinery. No cookies or API. Challenges and
  login pages fail without retries; attachment-only gym statements stay
  manual (`cpf test add`). Attachments are never downloaded or parsed.
  Problemset problem URLs are aliases of contest problem URLs. Valid site
  file-I/O names are recorded under `[config] io` on creation; refetch warns
  on differences and preserves config.

- **Kattis:** `open.kattis.com` problems from the statement HTML, including
  numbered sample tables and limits. Other instances, contests and bulk
  selections are unsupported; samples ZIPs are never fetched.

- **yukicoder:** `yukicoder.me` numbered public problems and contests from
  statement HTML. Japanese judge labels distinguish batch, special and
  reactive problems. Contests use shared membership and `--only`; lists,
  internal problem ids and API paths are unsupported. No language setting.

- **Jutge:** classic `P[0-9]{5}` problems use `jutge:P10047` independently
  of translation. The canonical page URL retains the requested language;
  refetch uses that stored URL, while a new bare identity defaults to `_en`.
  Public samples come only from each item's horizontal view (sites §8.47).
- **HUSC:** exact `coder.husc.edu.vn/problem/<code>`, `[a-z0-9]{1,20}`.
  A separate fl-theme parser supplies UTF-8 text metadata and samples; PDF-only
  statements are refused without requesting the PDF. DMOJ transport rules,
  saved HTML, cache/offline and standard I/O apply (sites §8.41).
- **DMOJ:** only `dmoj.ca/problem/<code>`, `[a-z0-9]{1,20}`. Samples are
  alternating input/output headings followed immediately by `pre` elements in
  the statement. No contests or bulk selection. Interactive samples are skipped.
  Synthetic fixtures follow DMOJ’s open-source templates; real-page cases remain
  pending because the site served a Cloudflare challenge.
- **Timus:** only `acm.timus.ru/problem.aspx`, with query identity `num=<n>`
  for archive numbers 1000–9999 and optional `space=1`. Ignore `locale`, refuse
  extra or repeated parameters, and request the English canonical URL
  `https://acm.timus.ru/problem.aspx?space=1&num=<n>`. Cache keys, provenance and
  page identity checks retain the query. Parse statement sample tables, including
  multiple data rows. No contests or bulk selection. Timus pages are UTF-8;
  the older Windows-1251 design note is obsolete. The shared UTF-8-only rule
  applies: any other declared charset is `unsupported{charset}`.
- **SPOJ:** only `www.spoj.com/problems/<CODE>/` (bare host normalizes;
  trailing slash optional), with case-sensitive `[A-Z0-9_]{1,8}` codes.
  One HTML request requires the matching code in `#problem-name`, a metadata
  table and statement body. Parse seconds/range maxima and MB limits. After
  the first example heading, extract labeled sections from one `pre` or pair
  successive blocks, preserving inner bytes and removing boundary blank lines.
  Author-written formats that do not pair warn `no_samples` and
  `samples_unparsed`; interactive statements skip samples. No contests or bulk
  selection. Identity `spoj:<CODE>`, submit `/submit/<CODE>/`, 2 s spacing.
  Synthetic markup follows Competitive Companion's open-source SPOJ parser;
  real-page fixtures remain pending after a Cloudflare 403 challenge.
- **Baekjoon:** `acmicpc.net/problem/<n>` only, with 1–6 decimal digits
  and no leading zero; `www.` normalizes to the bare host. One request gives
  title, Korean header-based limits (seconds and MB) and numbered HTML sample
  pairs using the shared canonical bytes. SPJ warns; interactive skips samples;
  function/output-only labels are unsupported. All other paths, including
  robots-disallowed status/submit/search, are refused before requests. Identity
  `boj:<n>`, submit URL `https://acmicpc.net/submit/<n>`, 2 s spacing.
- **Szkopuł:** `szkopul.edu.pl/problemset/problem/<key>/site/` only;
  keys preserve case. Request Polish first and English only after a PDF
  statement. Prefer the first inline HTML, extracting label-based samples
  and published memory; fixed language headers have separate cache keys.
  PDF statements and attachments are never requested or parsed. When both
  versions are PDF, record the batch problem without samples and warn
  `statement_pdf` and `no_samples`. No submit URL or bulk fetch.
- **oj.uz:** `oj.uz/problem/view/<ID>`, case-sensitive IDs, page title and
  limits, no PDF requests. Save the first static-host attachment ZIP unchanged;
  plain pairs supply normalized samples, grader packages only warn. Never configure
  a downloaded asset as a grader or checker.
- **Eolymp:** only `/problems/<n>` or `/<ll>/problems/<n>` on
  `eolymp.com`, normalizing www/basecamp. Canonical bare-host URL is also
  the submit URL. Identity `eolymp:<n>`, n = 1–9999999 without leading zeroes.
  Decode type-1 Next.js Flight chunks, locate unique problem, constraints and
  examples JSON nodes, and fetch each input then output from the separate
  `eolympusercontent.com` host. Preserve exact raw bytes. PROGRAM means batch;
  no checker/interactive hints. Each host uses 2 s courtesy. At most 20
  examples; zero valid. Contests (`/compete/...`), login and lists unsupported.
  Synthetic fixtures are written from scratch; see sites §8.24.
- **Quera:** one HTTPS GET to `quera.org/problemset/<pk>`; read exactly
  one `script#__NEXT_DATA__`, validate `props.pageProps.problem.pk`, and
  reject zip-only projects before publication. Normalize Markdown newlines,
  map Persian/Arabic-Indic digits in limits and heading numbers, and pair
  fenced input/output sections in order. Standard I/O; no contest parser.
- **Luogu:** only `www.luogu.com.cn/problem/<pid>` (bare host normalizes
  to `www.`), with case-sensitive `[A-Z][A-Za-z0-9_]{1,31}` ids. One HTML
  request supplies the `lentille-context` JSON: validate template and pid,
  collapse name, take per-test limit maxima, and preserve ordered sample
  strings with only the final-LF rule. Mirrored problems retain Luogu
  identity. Kind is batch because there is no reliable interactive marker.
  Chinese/English tolerance and multiple-answer phrases only warn. Shared
  caps, offline cache and 2 s permits apply. Record/recordnew/paste paths
  are never requested; login is `/auth/login`. No contests or bulk fetch.
  Submit opens the canonical problem page with `#submit`.
- **USACO:** only `usaco.org/index.php?page=viewproblem2&cpid=<n>`, with
  1–6 decimal digits and no leading zero. Validate both query parameters,
  in either order, and refuse all extras before requests. Preserve the
  canonical HTTPS query in cache/provenance and identity checks. One page
  supplies panel headings, statement and alternating sample headers with
  immediate `pre.in`/`pre.out` siblings. Use shared HTML canonical bytes.
  Modern stdin/stdout and file-I/O statements are batch. Valid input/output
  file specs are recorded under `[config] io` on creation; refetch warns on
  differences without editing config. Invalid or colliding names are refused.
  Unpublished limits are unavailable without warnings; an explicit time
  sentence supplies time only. The logo/navbar-only page means unknown cpid.
  Shared 2 s permit, no contests, bulk selection or submit URL.
- **Project Euler:** only `projecteuler.net/problem=<n>`, with `<n>` matching
  `[1-9][0-9]{0,3}`. Identity `projecteuler:<n>`, canonical and submit URL
  `https://projecteuler.net/problem=<n>`. Required content title, statement
  and matching problem-number heading; answer-only `output_only` metadata,
  zero samples. `401`, `403` and Security Verification/Cloudflare pages are
  challenges with durable cooldowns. Other paths are refused before requests.
- **QOJ:** only `qoj.ac/problem/<n>`, with `[1-9][0-9]{0,6}` numbers.
  Problem-page metadata and samples from its attachments ZIP, with one
  restricted cached-download redirect. Exact raw sample bytes, CRC/size
  validation, bounded inflation of selected entries only; no PDF requests,
  contests or bulk. Require one distinct answer suffix, then an exact
  `Interactive` badge inside `div.uoj-content` means interactive with empty
  samples and `interactive_samples_skipped`; skip the archive request and
  `no_samples` warning. Otherwise batch. This badge rule applies only to QOJ.
- **Universal Cup:** `contest.ucup.ac/contest/<c>/problem/<p>` identifies
  `ucup:<p>`; `/contest/<c>` identifies `ucup:<c>`. Both numbers use the QOJ
  grammar. Reuse QOJ page parsing, submission placeholders, ZIP reader and
  caps with the host parameter; attachments include `contest_id=<c>` and
  can return a ZIP directly or via the same restricted cached-download redirect.
  Dashboard tbody rows supply uppercase labels and same-contest problem links;
  use shared membership, --only, 50-member bound, budgets, refetch and offline rules.
  Another contest changes the stored problem URL while retaining identity.
- **UOJ:** only `uoj.ac/problem/<n>`, with the same number grammar and
  submission placeholders as QOJ. Parse exact Chinese prose limit forms in
  the statement article; PDF-only statements leave limits unavailable.
  The sample link returns a ZIP directly or via QOJ's one-hop cached-download
  shape on `uoj.ac`. Share QOJ's ZIP reader, selection and exact byte rules.
  Never request the separate attachment button, PDFs, submissions or hacks.
  Canonical and submit URL are the problem page; no contests or bulk.
- **LibreOJ:** `loj.ac/p/<n>` and `/problem/<n>` identify `loj:<n>`,
  with 1–7 decimal digits and no leading zero. One read-only POST to
  `api.loj.ac/api/problem/getProblem` uses a fixed JSON body derived from
  identity; never request the frontend or follow redirects. Accept HTTP 201,
  validate displayId, parse returned title/limits/kind and preserve sample
  string bytes with only the final-LF rule. Interactive samples are skipped;
  submit-answer kinds are unsupported. Body digests separate cache keys and
  replay matches both method and body. Shared 2 s permit, no contests or bulk.
- **AOJ:** frontend problem, course and challenge URLs and legacy query URLs
  resolve to case-sensitive `aoj:<id>` identities. The public description and
  samples JSON APIs use separate 2 s host permits, with no redirects or frontend
  requests. Validate ids and consecutive sample serials; preserve exact UTF-8
  sample bytes. Reactive/interactive statements skip the samples request.
  Synthetic descriptions follow the documented API because its host refused
  the development network's TLS handshake; the samples host answered.
  No contests or bulk selection.
- **Library Checker:** `judge.yosupo.jp/problem/<name>` identifies a problem.
  Fetch uses the official REST API and versioned public Google storage bucket,
  verifying exact sample bytes against hash.json. It downloads checker.cpp in
  the sample transaction, preserves user edits, and prints a [check] snippet
  to paste. Fetch never configures the checker; provide testlib.h yourself.
  Each wire host has a separate 2 s permit. No contests or submit URL.

Notes for later adapters: the shared decoder accepts UTF-8 only.
DMOJ samples come from HTML, its API
is metadata-only and rate-limited (90/min, CAPTCHA risk); Codeforces public HTML may be blocked, so its initial adapter
uses manual fallback with no cookies or API. Universal Cup, UOJ and QOJ share ZIP and
submission utilities; Universal Cup also enumerates public dashboards.
Szkopuł uses Polish/English inline HTML when available and records PDF-only
problems without samples; PDF content remains manual entry.

Legal: local caching only. Fixtures in the public repository are synthetic:
minimal markup written from scratch with each site's marker structure and
no site text. Parsers also need real structural variants, so minimal
excerpts of real pages (markup skeleton and sample blocks, prose stripped,
with a provenance file, reviewed per site) are kept outside the public
repository and reach CI only as an encrypted bundle pinned by version and
hash (sites contract §9). Pull requests from forks cannot decrypt it and
skip those cases visibly; every other CI run requires them (AtCoder reserves
rights; Project Euler content is CC BY-NC-SA 4.0; Library Checker is
Apache-2.0; Codeforces restricts commercial use).

## 7a. Archiving, tags and organisation

### Archive (initial feature release: conservative snapshots)

`cpf archive <problem|contest>` writes an **immutable archive snapshot** and
then retires the active copy. The user decides what the snapshot keeps and how
archives are laid out; the tool guarantees that nothing is lost by accident.
The archive contract has the exact plan, crash tables and recovery; this
section gives the shape and the reasons.

**Safety rules**
- Planning is always non-destructive; changes need `--apply`. A plan binds to
  the file inventory, configuration, destination and references; any change
  invalidates it.
- Only **tool-owned disposable** content (build outputs, run directories,
  caches) is discarded automatically. Every other file is preserved unless an
  explicit `discard` rule names it; files no rule mentions (e.g. `helpers.hpp`,
  `alt.cpp`) are kept, and the plan lists them. Locally edited downloaded tests
  and saved stress failures count as user content.
- Identity, tags, status, solution targets and the metadata that interprets
  tests (`tests.toml`) are always kept, whatever the keep profile says.
- Transaction: inventory and plan → stage on the destination filesystem (no
  cross-mount rename) → verify and fsync → publish the snapshot (manifest last).
  `keep` (copy-only export) is decided here, before anything is retired: it
  stops after the snapshot and changes nothing in the workspace. Every other
  mode then **retires** the problem by one atomic rename into
  `.cpforge/archive/<txn>/retired/` (journaled with the directory's object
  identity, so recovery never acts on a path that now names something
  else), clears the selection and the run facts, and finally **cleans up
  the retired tree only**: each file is revalidated against the snapshot
  hashes, and only matching files go to the configured **cleanup mode**
  (§11): `trash` (OS trash, default), `quarantine` (`.cpforge/quarantine/`,
  removed only by an explicit `cpf quarantine purge`; `retention_days`
  selects what such a purge may remove, nothing is purged automatically) or
  `delete` (irreversible, explicit only). Divergent, new or ambiguous files
  go to quarantine in every mode, and so do files a keep profile discarded
  when the mode is `delete`. Recovery tolerates "snapshot committed, source
  cleanup incomplete"; duplicates are preferred over loss. Editors can
  still save during the operation: a recoverable cleanup mode, not a
  last-second hash, is what protects that work. A file saved at the old
  path after retirement is reported by `status` and `fsck`, never removed.
  Under `delete`, bytes written through a handle opened before retirement
  and after the last check are lost, and the plan says so.
- Fixed lock order (workspace, then archive root); refuses while **any** job
  of the workspace is running (a job records no durable binding to its
  problem yet, so a running stress job blocks every archive) and while a
  fetch of the problem is incomplete; rejects source/archive overlap and
  symlink/junction traversal; disk-full, permission and cleanup failures are
  reported separately from snapshot success. Linux and macOS use the OS trash
  when safe; Windows uses quarantine-only cleanup under the archive contract's
  fallback rule because the pinned shell backend cannot guarantee recycling.
  A trash that copies instead of renaming can lose discarded files (never
  snapshot content), and the documentation says so. Network or cloud-synced
  archive roots are outside the initial durability guarantee; cpf warns about
  a known network filesystem.

**What to keep:** a base policy plus at most one named profile chosen
explicitly (`cpf archive --keep-profile minimal`). Overlapping automatic
status/tag rules are deferred (they need ordered first-match semantics).

```toml
[archive]
roots = ["~/cp-archive"]                    # all known roots, searched by cpf
default_root = "~/cp-archive"
layout = "{site}/{problem_id}"              # unique leaf {snapshot_id} always appended
contest_layout = "{site}/contests/{contest_id}"
keep = ["sources", "tests:custom", "notes"] # classes; metadata always kept
discard = ["tests:sample"]                  # explicit; unlisted files are kept
[archive.profiles.minimal]
keep = ["sources"]
discard = ["tests:sample", "tests:custom", "stress"]
```

"sources" means the solution target's declared files plus every file with a
configured language extension in the problem directory. The fetch history
is kept like metadata, since it is what tells downloaded tests from user
content; submission versions are regenerable tool output and are omitted
unless `keep` names `submit`.

**Layouts:** typed scalar placeholders only (`{site}`, `{problem_id}`,
`{contest_id}`, `{label}`, `{contest_date_year}`); each expands to exactly one
sanitised path component; a missing value is an error, never an empty string;
`{snapshot_id}` is always the leaf. Expanded values are frozen in the
manifest, so later tag or title changes never move an archive. Validation
covers Windows reserved names and trailing dots/spaces, separators, drive/UNC
forms, case and Unicode-normalisation collisions, length limits, and names
inside the payload, all before anything is published. `--to <dir>` overrides
the root for one operation. Title-derived slugs and `{tags}` are not layout
fields.

**Contests:** a contest snapshot stores `contest.toml` (labels, order, limit
overrides) and references problem snapshot IDs; it is complete only when every
member snapshot is committed (its manifest is the completion marker, written
last; an incomplete contest snapshot is listed as such and restores only with
`--partial`). A problem still referenced by another active contest is
snapshotted but not retired; retiring it is a separate explicit operation.

**Conflicts and restore:** snapshots are immutable with unique IDs; default
conflict behaviour with an existing snapshot is an error; `new` writes
another snapshot beside it; `reuse-identical` only after a full equivalence
check (inventory, bytes, metadata, identity); no merging.
`cpf restore` restores *retained content*, not a reversal of a lossy archive:
it copies into staging, validates, then commits without consuming the
snapshot; an existing active problem with the same identity is a conflict
(`--into <dir>` restores beside it). The manifest records schema and snapshot
IDs, file inventory with hashes, sizes and executable bit, problem and
membership metadata, solution targets, test definitions, relevant effective
config as data, explicit omissions, and unresolved external dependencies
(templates, library paths, toolchains), which restore reports. Restore and
search never execute hooks; manifest paths are validated as untrusted input,
and writer and reader share one set of limits (files, bytes, path length),
so cpf never writes a snapshot its own restore refuses. Restore checks that
every destination ancestor is a real directory immediately before
publishing; this containment is path-based, so a concurrent swap of a
directory after the final check is outside the guarantee, as for every
workspace path.

Deferred: permanent selective deletion without quarantine, overlapping rules,
archive merging/relocation, cross-machine sync.

### Tags, status and notes

The organisation rules are storage contract §5.9.

- **Tags** on problems and contests (`cpf tag cses:1068 dp graphs`,
  `cpf untag …`); free-form ASCII words compared case-insensitively, stored
  in `problem.toml` / `contest.toml` so they travel into the archive.
- **Status** per problem is user-maintained workflow state set by `cpf
  mark`: built-in `new`, `in-progress`, `solved`, `skipped`, plus values
  configured in `status.values`; a problem never marked counts as `new`.
  Passing samples never sets `solved`. `upsolve` is a tag, so it can
  coexist with any status. Contests have tags only; their status is derived
  from their members' and never stored. Dates are named fields
  (`created_at`, `updated_at`, `solved_at`, `archived_at`), stored in UTC;
  `solved_at` keeps the first solve. `cpf status` and `cpf ls` filter by
  status, tag, site, contest and date with one shared grammar; date
  filters use local calendar days.
- **Notes:** an optional `notes.md` per problem (ideas, editorial links).
  `cpf notes` creates it empty if absent and prints its path; cpf never
  writes it otherwise. Archive rules keep it like any other class.
- `cpf ls --archived` lists snapshots only, from their summaries in the
  archive roots. `cpf search` scans the workspace metadata and notes, then
  (unless `--no-archives`) every snapshot's summary and bounded notes file
  (archive contract §8). Both read files directly, without a database or
  index, and every result says whether it is an active problem or a
  snapshot. A search that reaches its file, byte or traversal bound says
  the result is incomplete, and unreadable roots or malformed summaries
  are reported, never hidden behind "no matches".

### Feature backlog (to prioritise later)

Collected so nothing is lost; each item needs its own design before work:
contest timer and status board; per-problem time tracking; solution
snippets/library insertion; templates per site or tag; multiple solutions per
problem (e.g. `main.cpp`, `brute.cpp`, `alt.cpp`) with a selectable target;
per-problem language override; statistics (solved per tag/site/month);
import/export of an existing directory tree; watch mode (rerun tests on
save); diff viewer for failing tests; clean command for build/run outputs;
shell completions; `cpf doctor` (toolchains, limits support, config
validity).

## 8. Machine-readable interface

`--json` produces a versioned report (one JSON document) or `--events` a JSONL
event stream; diagnostics on stderr; child output goes to run artifacts or
encoded events, so raw `cpf run` passthrough stays separate. Stable,
documented exit codes. The later editor RPC wraps the same job API.

## 9. Architecture

Start with one library crate (modules: `model`, `workspace`, `config`,
`jobs`, `supervisor`, `compare`, `check`, `stress`, `sites`, `http`,
`report`) and one binary crate; split crates when dependency or platform
boundaries justify it. The TUI is a separate binary module over
`jobs`. Dependencies kept modest and pinned: clap, serde/toml, Tokio (chosen
in the CLI foundation), reqwest with rustls (automatic redirects, retries and
decompression off, because cpf's dispatcher does them under its permit and
bounds), html5ever, the `trash` crate for the OS trash and `jiff` for local
dates; ratatui later. A `testlib.h` pinned by commit and hash is vendored for
CI only and is not part of a release.

## 10. Testing the tool

Archive/fetch: crash injection at every commit boundary, edit during copy,
concurrent destination creation, shared-contest problems, cross-filesystem
moves, disk full, Windows sharing violations, symlinks/junctions, restore
conflicts. Runner: descendants, inherited pipes, huge output, slow and crashing
checkers, stale binaries, paths with spaces and Unicode, cancellation,
concurrent workspace operations. Fetch: interrupted downloads, edited samples
during refetch, zero-sample refetch, collisions, crash at every journal step.
Adapters: synthetic fixtures in the repository for every marker and edge case
(missing, duplicated, challenge, login pages), and the private excerpt corpus
of real structural variants (both statement languages, unusual tasks)
delivered to CI as described in §7, with a check that every case ran. Live
smoke tests (a few requests, weekly and on demand) are advisory and never
gate a merge. CI on Linux, macOS and Windows; on Windows the operations that
start processes are tested as refusals until the Windows supervisor exists.

## 11. Decisions and open questions

Design decisions:

- Initial feature release sites: **AtCoder, CSES, Codeforces, Kattis, yukicoder, DMOJ, HUSC, Timus, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, USACO, Baekjoon, SPOJ, Eolymp, oj.uz, QOJ, Universal Cup, UOJ, Library Checker and Project Euler** (public
  HTML; CSES problemset and public numbered contests; Codeforces problems,
  contests and HTML gyms, best effort with manual fallback and no cookies
  or API; Kattis open.kattis.com problems from statement HTML; yukicoder problems and contests; DMOJ problem HTML; HUSC fl-theme text HTML; Timus archive HTML; Baekjoon numbered problem HTML; SPOJ uppercase-code problem HTML; Eolymp Flight JSON and raw files; oj.uz metadata and attachment ZIPs; QOJ, Universal Cup and UOJ metadata and sample ZIPs; Library Checker REST and public bucket; Project Euler answer-only metadata). CSES collections and login-only contests are not supported.
- Test publication: **catalog commit with a fetch journal** (§4.3), not
  generation directories, because downloaded tests are editable files.
- Retained originals of downloaded tests (a content-addressed store) are
  dropped (2026-12-19): unregistered revision pairs plus durable fetch
  history are the permanent design for conflicting upstream samples
  (`design-workspace.md` §6.4).
- Report schema 1 is extended in place with checkers, interactors, scores,
  sessions, stress and submission before the first release, so the
  pre-release already carries every variant.
- Runtime: **Tokio**, with a small platform supervisor abstraction; the
  CLI foundation spike validates process lifecycle.
- Archive cleanup is configurable (`cleanup = "trash" | "quarantine" |
  "delete" | "keep"`, per run and per profile). Default: `trash` (OS trash:
  macOS Trash through the in-process file manager call, freedesktop trash;
  Windows always uses quarantine), falling back to `quarantine` when a trash
  move fails after its items were reconciled; `delete` only explicitly with an
  irreversible-warning in the plan. `keep` is not a cleanup step: it is a
  copy-only export chosen before retirement. The other modes run only after
  the snapshot is verified and published, and only on the retired tree.
  `retention_days` applies only to an explicit `cpf quarantine purge`.

The combined contract amendment makes these conservative choices where
the proposal left mechanics open:

- Cache eligibility is argv plus managed cwd only; shell and external
  artifact-test builds fall back uncached. Cache policy is global, role
  builds included; no per-role override. Keys encode typed path slots before
  rendering stable paths, and the cache root/modes are inputs. Per-key locks
  wait at most 5 s before uncached fallback. Tree manifests cap at 4 096 rows
  / 1 MiB; unmanifestable results remain successful but uncacheable, with no
  claimed complete digest. Cache errors warn and rebuild, job-copy errors
  are infrastructure. Busy eviction is skipped; cache clear reports 8.
- Output-only uses global run stdout cap (64 MiB default), 1 024-byte pattern
  and path bounds, whole-enabled-catalog injectivity and no-follow regular
  files. Nonregular/aliased paths refuse; capture I/O is infrastructure.
  Oversize has an explicit output_rejected test verdict, no invented OLE
  execution, and no reusable oversized fingerprint. Local submission has
  a problem-owned output_only.submit stage, initially populated submit_dir,
  and no generic packaged-artifact test; file-count/size submission caps
  remain the existing 256 / 64 MiB / 256 MiB limits.
- Shrinking uses §6.5's ascending doubling/refinement schedule: stop before
  a non-increasing or ≥ M next size, and at the first match in each phase.
  Try the original seed then up to 8 deterministic extra seeds by default,
  stopping seeds at once on a match; at most 1 000 configured attempts,
  size/bytes/earliest tie order, and separate admission-only budgets.
  It conflicts with keep-going.
  A committed original is required; improved results use an immutable -s
  sibling, consuming a second save slot and ordinary binary caps. Replay
  prefers the verified committed child; malformed children refuse.
- Playback requires new transcript format 2, atomic partial-forward order,
  explicit closes and hashed files; old traces are diagnostic-only. Source
  selection is a retained failed test or saved candidate session. It compares
  all observed S output, feeds only forwarded I prefixes, and uses the source
  idle bound or 1 s. Eager still respects backpressure/close. A mismatch
  closes stdin then supervises to completion; idle terminates ordinarily.
  Exit 0 requires both matched bytes and raw termination, with no run fact.
  Playback traces cannot themselves be sources.
- Two-pass raw run is refused. Bridge is testlib-only; PE stays PE, bridge
  points are unsupported, unverified handoff gives unchecked, and stage
  failure skips later stages. A declared checker_run1 boolean adds a wrapper
  argument after normal profile args. Bridges get an empty testlib
  compatibility answer; brute final checker uses its own pass-2 output as
  provisional answer (empty under answer=none), explicitly a self-check.
  Brute bridge rejection is oracle
  failure; bridge crash/protocol failure is judge failure. Limits are per
  stage, and persistent sessions and file I/O stay refused.
- Job reports now use schema 2 (2026-12-18, report §4.17), retaining
  schema-1 readers, with independent build ids,
  explicit optional execution relationships and bounded summaries. Ordinary
  report bounds add 32 KiB plus 512 bytes per test; stress uses 2 MiB, and
  format-2 transcripts reserve 69 273 600 bytes per session. These are
  conservative reservations, not larger live output quotas.

The former schema-freeze wording, run-id/build-id identity, shared-build
prohibition and deferred-feature refusals conflicted with the approved
scope; this amendment replaces them. No contract choice remains open for
these five features. Implementation and review remain separate work;
persistent CLI admission and recorded-membership/seed reruns are implemented.
Interrupted validators settle their admitted records under shared-S
supervision. Engine and end-to-end CLI/fsck regression tests are present but
have not been compiled or executed locally. Persistent cases now record
format-3 transcripts and support fresh-interactor playback (execution §9b.1).
Human output prints session size, verdicts and shared resources once; History
and transcript views show positions and per-case boundaries. Active Live
membership/position integration remains pending. Ordinary format-2
interactor-side playback is supported by the schema-2 amendment (report §4.17).

Additional decisions: name **cpforge**, command `cpf`; default
cleanup mode `trash`; float comparison methods configurable, integer answers
strict by default (`compare-spec.md`); custom checkers and interactive
problems with adaptive interactors ship in the initial feature release, with the two-process
mechanics (connected runs, relay) built in the CLI foundation's supervisor phase;
`distill` integrates through the generic `submit` stage rather than a built-in
adapter; search is unindexed, with bounds. No open questions are listed here.
