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

## Interactive tests and adaptive correctness

An interactive problem declares `[check] kind = "interactive"` and an
interactor in `[check.interactive]`. `checking` selects `interactor`,
`checker`, or `interactor+checker`; the latter two require `[check] checker`.
`cpf test` runs each test in a fresh session. `cpf interactor-test` checks
only the known-good and known-bad solutions declared in
`[check.interactor_test]`.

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
