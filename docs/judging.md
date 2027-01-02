# Configuring judging

`cpf test` builds the selected solution and judges its registered tests
on Linux and macOS. Windows refuses process execution with exit status 10.
Interactive problems run the solution and interactor as a connected pair.

The examples below are separate edits to an existing `problem.toml`.
`[check]` lives beside `[problem]` and `[config]`; merge keys into existing
tables. Role paths are relative to the problem directory. Supply the named
programs, sources and headers yourself. Use `cpf config check` to validate
configuration and `cpf config show` to inspect its effective values.

## Comparators

Without a checker, `[check] kind = "compare"` uses `[config] compare`.
Choose `exact` for bytes, `tokens` for whitespace-separated tokens, `lines`
for line comparison, or `float` for numeric tolerances. For example:

```toml
[config]
compare = { tokens = true }

[check]
kind = "compare"
```

For floating-point answers, replace the `compare` value with
`{ float = { abs = 1e-6, rel = 1e-6 } }`. See the
[comparator specification](compare-spec.md) for exact comparison rules.
A comparator needs an answer to check a test; a test with no registered
answer runs but is reported as unchecked.

## Simple checkers

A simple checker receives three paths: input, solution output and answer.
Exit 0 accepts, exit 1 rejects as wrong answer; other exits, signals and
limits are checker failures. An exception that exits 1 also looks like a
wrong answer, so use testlib when that distinction matters.

```toml
[check]
kind = "checker"
checker = { sources = ["checker.py"], language = "python", profile = "simple" }
```

## Testlib checkers

A testlib checker receives input, output, answer, report and `-appes`.
It must write an APPES report whose outcome agrees with its exit code;
stderr is diagnostic text, not a substitute for the report.

```toml
[check]
kind = "checker"
checker = { sources = ["checker.cpp"], support_files = ["testlib.h"], language = "cpp", profile = "testlib" }
```

Use your own `testlib.h`; see the [tested profile](testlib-profile.md) for
the header version, supported outcomes and default exit codes. A prebuilt
checker may instead use `{ program = "checker", profile = "testlib" }`;
its program must follow that default profile.

## Validators

A validator checks test input before the solution runs. The simple profile
receives the input path as an argument and the input on stdin: exit 0 means
valid, 1 means invalid, and other exits mean validator failure. Invalid
input is a test-data error, not a wrong answer by the solution.

```toml
[check]
validator = { sources = ["validator.py"], language = "python", profile = "simple" }
```

For a testlib validator, use `profile = "testlib"` and include its header
in `support_files` if built from source. It receives input on stdin with
no appended arguments; any nonzero exit means validation failed, without
distinguishing invalid input from a validator error.

## Answers

`answer = "file"` is the default policy. A checker requires a registered
answer for every selected test; an omitted answer refuses the job with
exit 7. A comparator instead leaves that test unchecked. A registered
zero-byte answer is present and valid; a registered path that is missing
refuses the job with exit 8.

For a constructive problem whose checker can judge without a reference
answer, declare that it accepts an empty answer:

```toml
[check]
kind = "checker"
checker = { sources = ["checker.py"], language = "python", profile = "simple" }
answer = "none"
```

This passes an empty answer file for a test whose catalog entry omits
`answer`; a test with a registered answer still uses it. `answer = "none"`
is invalid with `kind = "compare"`.

## Scored problems

Enable points explicitly for a checker that reports scores:

```toml
[check]
kind = "checker"
checker = { sources = ["checker.cpp"], support_files = ["testlib.h"], language = "cpp", profile = "testlib" }
scoring = { points = true, scale = 100, aggregation = "sum" }
```

Testlib's `points` outcome supplies a raw score between 0 and the scale,
with at most nine fractional digits. An accepted test scores the full
scale; a rejected test scores zero. `sum` adds per-test scores; `min`
takes the minimum. A test without a score makes the aggregate incomplete,
and no tests gives `no_tests`. Checker failures have no score.
The default `scoring = "pass_fail"` rejects a points outcome as an
unsupported protocol. Points tables are invalid with `kind = "compare"`.

## Subtasks and groups

Groups model weighted subtasks. For a comparator, put this in
`problem.toml` (the example assumes enabled `sample-*` and `small-*` ids):

```toml
[check]
kind = "compare"
scoring = { groups = true }

[[check.groups]]
name = "samples"
points = 0
tests = ["sample-*"]

[[check.groups]]
name = "small"
points = 30
tests = ["small-*"]
policy = "min"                 # default; or "mean"
requires = ["samples"]

[[check.groups]]
name = "large"
points = 70
policy = "mean"
requires = ["small"]
```

Assign the remaining enabled tests explicitly in `tests.toml`, for example:

```toml
schema = 1

[[test]]
id = "large-1"
input = "tests/large-1.in"
answer = "tests/large-1.ans"
origin = "custom"
enabled = true
group = "large"
```

For a points checker, keep its checker declaration and instead use
`scoring = { points = true, scale = 100, aggregation = "groups" }`.
Each test contributes its score divided by scale, or 1/0 for pass/fail.
`min` takes the smallest fraction (all-or-nothing for comparator tests);
`mean` averages fractions, allowing partial credit. Multiply by group
points; values truncate once to nine fractional decimal places.

Declare 1–64 groups with unique identifier names and integer points
0–1 000 000 000. Patterns match the whole test id and support only `*`.
Every pattern must match an enabled test, every group must be nonempty,
and every enabled test needs exactly one group. Overlapping patterns
within one group deduplicate; assigning a test by both pattern and catalog
`group` is an error, even for the same group. `cpf test add --group <name>`
records an explicit assignment, including with `--from-stress`;
`test register` has no group flag, so edit its entry yourself.

`requires` names groups that must be `full` before this group earns credit;
forward references are allowed, unknown/duplicate names and cycles refuse.
Even a zero-point prerequisite must have every test at full credit. Missing
results, unselected members or incomplete dependencies make a group
`incomplete`; otherwise an unmet requirement makes it `blocked` at zero.
Other states are `full`, `partial` and `zero`.

Human output shows each group before the total, for example
`group small: 30/30`, `group large: blocked by small`, or
`group large: incomplete`. Reports retain the group states and requirements.
`--case` does not select prerequisites automatically: partially selected or
untouched groups stay visible but are excluded from total/max. The total
labels partial selection; a points job is full only with complete selection
and all groups full. A scored partial selection exits 1. Comparator problems
report group scores but keep their ordinary verdicts and exit statuses.
Disabled tests cannot be selected on grouped problems. Stress uses the
problem's own judge and per-iteration score, without groups.

See [configuration §9.1.5](contracts/config.md#915-scoring) and
[report §2.13](contracts/report.md#213-scores) for the exact rules.

## Per-test checker overrides

Declare up to 16 named checkers in `problem.toml`, using the same built or
prebuilt role spec as the main checker:

```toml
[check.checkers.geometry]
sources = ["geometry_chk.cpp"]
support_files = ["testlib.h"]
language = "cpp"
profile = "testlib"
```

Add exactly one override to a `[[test]]` entry in `tests.toml`:

```toml
check = { checker = "geometry" }
# Alternatively:
# check = { compare = { tokens = true } }
```

The override replaces that test's judge; other tests use the problem default.
Named checkers inherit the problem's scoring mode and scale. A comparator
override on a points problem awards full scale or zero. Answer requirements
follow the effective judge: a comparator with no answer is unchecked, while
a checker requires one unless `answer = "none"` permits an empty answer.
Only checkers used by selected tests are captured and built, once each.
Unknown references refuse even on disabled entries.

Overrides work on batch, output-only and two-pass problems; interactive
problems refuse them. Human results mark overrides, and JSON includes
`tests[].check_override`. Stress ignores catalog overrides and named checkers.
See [configuration §9.1.5](contracts/config.md#915-scoring).

## Resource limits

Published judge limits default to advisory warnings. Enable time and memory
independently with `--judge-time enforce` and `--judge-memory enforce`; use
`off` to disable either policy. Judge limits apply only to the solution,
including interactive and stress runs. Debug profiles suppress judge policy.
See [Judge limits](../book/src/testing.md#judge-limits) for CPU/wall accounting,
platform memory mechanisms, fallback and config layering. Explicit local
limits remain available on the solution's run stage in
`problem.toml`, choosing settings supported by your host:

```toml
[config.run]
deadline_s = "2s"               # wall deadline for each run
limits = { cgroup_memory = "512MiB", cgroup_pids = 256, cpu_time = 2 } # Linux
# On macOS, use instead:
# limits = { sampled_memory = "512MiB" }
```

Global/language build and run stages can also declare `limits`; built judge
roles inherit their language stages, including the problem’s matched site
settings; see [per-site settings](contracts/config.md#66-per-site-settings). `--deadline <duration>` overrides only
the solution run deadline, not builds or judges. Memory values accept positive
integer bytes or integer size strings (`KiB`/`MiB`/`GiB`/`TiB`,
`kB`/`MB`/`GB`/`TB`), rounded up to a page. `cpu_time` is integer seconds
1–86 400, and `cgroup_pids` is an integer task count 1–4 194 304.

| Local mechanism | Linux | macOS | Windows |
|---|---|---|---|
| `cgroup_memory` | cgroup v2 `memory.max`, requires delegation | unavailable | execution unavailable |
| `address_space` | `RLIMIT_AS`; allocation failures keep ordinary outcomes | unavailable | execution unavailable |
| `sampled_memory` | unavailable | sampled process-group physical footprints | execution unavailable |
| `cpu_time` | per-process `RLIMIT_CPU` | refused (`not_validated`) | execution unavailable |
| `cgroup_pids` | cgroup v2 `pids.max`, including threads | unavailable | execution unavailable |

Use `cpf doctor` for informative probes; unsupported explicit limits refuse
before admission (exit 7), with no substitute mechanism. Required setup or
installation failures after admission prevent that run from starting.
Windows has no working job supervisor; the contract's `job_commit` mechanism
is not currently enforceable.

Linux memory accounting includes cache and kernel charges and uses
`memory.peak` when available, separately from wait4 peak RSS. With no
delegation, wait4 accounting remains available. An explicit cgroup limit
requires a delegated writable cgroup; see [setup and capability details](commands.md#local-limits-and-capabilities).
Swap is disabled only when supported and verified. Linux reports MLE when
both local OOM and OOM-kill counters are positive; an address-space
allocation failure alone does not imply MLE.

macOS samples the sum of current group members' physical footprints at a
10 ms target interval. Incomplete samples cannot trigger MLE; sampling can
miss spikes, double-count shared pages and overshoot without a bound.
Processes that leave the group escape it. The displayed primary peak is the
root's lifetime physical footprint, excluding descendants, or a partial
sampled root peak if the final read is unavailable.

CPU limits install soft=request, hard=request+1 second and are inherited
per process: children each have their own allowance. CPU TLE classification
requires a natural root SIGXCPU with waited CPU at least soft minus 100 ms,
or a non-cpf SIGKILL with CPU at least soft. Waited usage includes the root
and waited descendants, so it has broader scope than enforcement; this is a
classification policy, not causal proof. A pids hit makes fork/clone fail
with `EAGAIN` and adds a diagnostic; the program's ordinary outcome decides.

See [configuration §7](contracts/config.md#7-deadlines-limits-retention) and
[execution §7](contracts/execution.md#7-limits-and-measurements).

## Output-only problems

An output-only problem judges files you supply, without a solution build
or run:

```toml
[problem]
kind = "output_only"

[output_only]
files = "outputs/{test}.out"    # default

[check]
kind = "compare"               # or an ordinary checker declaration
```

For test id `sample-1`, put the submitted output at `outputs/sample-1.out`
in the problem directory, then run `cpf test`. Keep input and reference
answer entries in `tests.toml` as usual. Validators, answer policies,
scoring, groups and per-test overrides still apply. Remove explicit solution
settings from `[config]` (language, sources, support/solution files, entry,
build, run and io); inherited defaults are unused.

The pattern must contain exactly one `{test}` and no other placeholder,
use portable relative components and stay outside reserved tool trees.
Mappings for all enabled tests must be distinct. Selected files must stay
inside the problem, be regular files without link components, and have no
same-file aliases. Capture freezes their bytes before judging, capped per
file by global `[run] stdout_cap` (default 64 MiB). Missing output is WA;
oversized output is `OUTPUT-REJECTED`, both exit 1 and zero credit. Capture
I/O errors are infrastructure failures (10). `--case` cannot select a
disabled output-only test.

`build`, `run`, `stress`, `interactor-test` and custom commands needing a
solution build or per-test execution refuse this shape. `submit-prep`
supports local file-set copy and optional packaging through
`[output_only.submit]`; packaging is untested (`test = false`), with no
remote upload or automatic site format. See
[output-only commands](commands.md#output-only-judging),
[configuration §9.4](contracts/config.md#94-output-only-targets) and
[submission §17](contracts/submit.md#17-file-set-and-two-pass-submission-amendment).

## Two-pass problems

A two-pass problem builds the solution once and starts two fresh processes
per test, with an optional bridge transforming pass 1 output into pass 2
input:

```toml
[problem]
kind = "run_twice"

[check]
kind = "checker"
checker = { sources = ["checker.cpp"], support_files = ["testlib.h"], language = "cpp", profile = "testlib" }

[check.run_twice]
bridge = { sources = ["bridge.cpp"], support_files = ["testlib.h"], language = "cpp", profile = "testlib" }
checker_run1 = false            # default
```

The solution reads `CPF_RUN`, injected last as `"1"` or `"2"`, to choose
its pass. Builds, validators, bridge and final checkers do not receive this
injection. There is no `{run}` placeholder. Pass 1 reads the original input;
without a bridge its stdout becomes pass 2 input verbatim. Pass 2 inherits
no files, memory or environment mutations from pass 1.

The optional bridge uses only the testlib profile. It receives original
input, pass 1 output, an empty compatibility answer, report and `-appes`
as arguments, with null stdin. Its stdout becomes pass 2 input only after
exit 0 and a valid agreeing `ok` report. WA/PE rejects the test; points,
protocol errors, crashes or bridge limits are checker failures attributed
to the bridge. Supply your own testlib header and any required wrapper.

The final checker gets original input/answer and pass 2 output. Setting
`checker_run1 = true` appends the path to pass 1 output after ordinary
profile arguments; the checker must accept this extension (a testlib wrapper
must remove it before registration). It requires a main or named checker
used by an enabled test. A comparator simply judges pass 2 output.
Answers, scoring, groups and overrides follow batch rules.

An optional validator runs first. Each pass and bridge has independent
limits, caps, working directory and measured usage. The first failure stops
later stages, and reports identify run 1, bridge or run 2. `cpf build`
builds once; raw `cpf run` refuses. File I/O and interactor-test are invalid,
and custom `for_each_test` commands refuse the two-pass protocol.

Stress search, shrinking and replay run both passes for brute and candidate;
the candidate uses the successful brute's pass 2 output as answer. A final
checker self-checks the brute before candidate admission. Submission artifact
testing also runs both passes. Persistent multi-case sessions remain
unavailable. See [configuration §9.7](contracts/config.md#97-two-pass-problems),
[execution §2.3](contracts/execution.md#23-two-pass-execution) and
[stress §8.2](contracts/stress.md#82-two-pass-stress-and-transcript-playback).

## Interactive tests and adaptive correctness

An interactive problem declares `[check] kind = "interactive"` and an
interactor in `[check.interactive]`. `checking` selects `interactor`,
`checker`, or `interactor+checker`; the latter two require `[check] checker`.
By default, `cpf test` runs each test in a fresh session. `cpf interactor-test` checks
only the known-good and known-bad solutions declared in
`[check.interactor_test]`.

The `persistent` boolean in `[check.interactive]` defaults to `false`.
`true` requires `mode = "relay"` and `checking = "interactor"`; file I/O and
run-twice are incompatible. Test jobs and declared interactor-test solutions
share one solution process across selected cases. The first failure ends the
session; later members are `not_run{session_ended}`. Persistent reruns retain
recorded membership order, accepted prefixes and available seeds; a selector
builds a shorter session. Previously unstarted interactors draw seeds only
if newly admitted. Changes to persistence or seed declarations refuse.

Each persistent case records a format-3 transcript with its session position
and measured boundary count. Failed cases retain it in that interactor's run
directory; passing cases remove it. `cpf interactor-test --replay-transcript`
replays a failed case against a fresh current interactor and closes its stdin
at the boundary. Solution-side playback is unavailable because the case
depends on earlier cases.

Human output prints the session size, each test verdict, and shared solution
resources once. History and per-case transcript views show the case position;
active Live position integration remains pending. Native engine/CLI/UI tests
have been added but not compiled or executed locally under the no-build
constraint. See [configuration §9.1.1](contracts/config.md#911-keys).

Adaptive correctness is the problem author's contract. Document it in the
problem's `interactor.md`; cpf does not verify it. Passing
`cpf interactor-test` does not prove the contract. Copy this template and
replace the bracketed text:

```markdown
# Interactor contract

## Allowed response space
[Define legal queries, responses, query limits, and how each adaptive
response preserves at least one valid answer consistent with the dialogue.]

## Acceptance rule
[Define when the solution is accepted or scored, including termination and
any follow-up checker. Where required, the dialogue uniquely determines
the answer; state how that condition is established.]

## Seeds used
- Interactor: [none, seed = "env" using CPF_SEED_INTERACTOR, or seed = "argv"
  through a wrapper that removes the seed before testlib registration; explain its use].
- Solution: [none, or solution_seed = "env" using CPF_SEED_SOLUTION; explain its use].
- Generator (if used): [argv seed; explain its use].
- [List other randomness and external state, if any.]

cpf does not verify this contract. cpf interactor-test only checks declared
solutions; passing those checks does not prove adaptive correctness.
```

## File-based input and output

For a batch solution that opens files in its working directory:

```toml
[config]
io = { input = "task.in", output = "task.out" }
```

`cpf test` stages the input as `task.in`, gives the solution null stdin,
and judges `task.out`. Stdout is still captured but is not judged when
`output` is set. Either key may be omitted: without `input`, stdin carries
the test input; without `output`, stdout is judged. Names must be single
portable filename components and must differ even on case-insensitive
filesystems. The solution must use its own fresh run directory, the
default `cwd`.

`cpf build`, raw `cpf run` and `cpf cmd` ignore `io`; they do not stage or
collect these files. `cpf stress` refuses a problem declaring `io` with
exit 7. File I/O is invalid for interactive problems.

The authoritative rules are in the [configuration contract](contracts/config.md#9-problem-kinds)
for judging, answers and scoring, and [§6.2](contracts/config.md#62-target-selection)
for file I/O.
