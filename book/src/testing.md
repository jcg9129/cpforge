# Run and test solutions

Test a local sum solution against your own input. In `problems/local/sum/`,
write this addition solution to `main.cpp`:

```cpp
#include <iostream>

int main() {
    long long a, b;
    std::cin >> a >> b;
    std::cout << a + b << '\n';
}
```

Create `tests/small.in` with `1 2` and `tests/small.ans` with `3`, each ending
with a newline. Register them:

```sh
cpf test register tests/small.in --answer tests/small.ans --id small
cpf test ls
```

![The registered test catalog](images/generated/catalog.svg)

`tests.toml` is the catalog. A file in the directory does not run until it is
registered. `test register` keeps existing files in place. They must be in
the problem's `tests/` directory, and the paths are relative to your current
directory. `cpf test add --input <file> --answer <file>` instead copies the
bytes of files from anywhere into tool-owned custom test files and assigns an
id. Omit `--answer` only when you intend to run without verifying output.
`test ls` shows registered tests, candidates and strays.

Run one test, with up to two tests in parallel:

```sh
cpf test --case small --jobs 2
```

![One selected test passes](images/generated/testing.svg)

Without `--case`, cpf runs enabled catalog tests. On ordinary batch problems,
an explicit case can select a disabled test. Grouped and output-only problems
refuse disabled cases.
`cpf test disable small` keeps a test but skips it by default;
`cpf test enable small` restores it.

| Verdict | Meaning |
|---|---|
| `OK` | The judge accepts. |
| `WA` | Wrong answer. |
| `PE` | Presentation error. |
| `TLE` / `MLE` / `OLE` | Time, memory or output limit exceeded. |
| `RE` | Runtime failure. |
| `CE` | Build failure. |
| `CHECKER-FAILED` | The judge could not decide. |
| Unchecked | No verified answer. |

Each test line shows the verdict, elapsed time and measured memory when available:

```text
small  OK   12 ms  3.1 MiB
small  WA   12 ms  3.1 MiB  line 1, token 1: expected 3, got -1
small  RE   12 ms  3.1 MiB  segmentation fault (SIGSEGV)
```

A run ends with one summary such as `WA  1/2 passed`. The default token
comparison is implicit; other comparators and checkers are named in the
summary. Runtime and limit failures show their cause without an output
comparison. If there are no tests, add one with
`cpf test add --input <file> --answer <file>`.

Read diagnostics as well as the verdict. The [exit table](troubleshooting.md)
distinguishes solution failures from build, verification and judging failures.

Use `cpf run` to type input into a single run. It builds and connects your
terminal directly to the solution. End input with Ctrl-D on Unix when needed.
It does not compare output with a registered answer. Use `cpf test` for that.

Set `[config.run] deadline_s = "2s"` in `problem.toml` for a local wall
deadline, or override it once with `cpf test --deadline 2s`.
Published site limits are metadata; they do not install CPU or memory limits.
Use [judging](judging.md) to choose host-supported limits. Parallel runs can
inflate wall time; use one job for timing work.

| Option | Effect |
|---|---|
| `--case ID` | Select a test id; repeat to select more. |
| `--jobs N` | Run 1–4 tests at once. |
| `--deadline 2s` | Override the local wall deadline for one run. |
| `--watch` | Rerun after relevant source, config or test changes. |
| `--no-cache` | Bypass build reuse. |

Use `cpf test --watch` for repeated edits.
Ctrl-C stops the watch. It keeps its initial problem even if you switch
elsewhere. `cpf ui` also has a watch toggle.

The build cache reuses supported builds when their captured inputs match.
Use `cpf cache clear` to remove reusable builds.
External headers, libraries and host state are not all in the key. Bypass or
clear the cache after those change. See [build reuse](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#build-reuse-and-cache-maintenance).
Next, [choose a judge](judging.md) when plain comparison is insufficient.

For file-I/O problems, `cpf test` uses the names in `[config] io` in
`problem.toml`: it stages the input and judges the declared output file.
Codeforces, USACO and infoarena fetches record these names when creating the problem.
Refetch warns about differences and preserves your declaration. File-based
I/O remains unsupported by `cpf stress`.

## Catch undefined behaviour

Run `cpf test --debug` while developing (or press **D** on the Problem screen).
C++ gets sanitizers and library bounds checks; Python gets development mode;
Java gets assertions. For example, this read is outside the vector's size,
even though `reserve` allocated enough storage that a normal run may pass:

```cpp
#include <iostream>
#include <vector>
int main() {
    std::vector<int> values(1);
    values.reserve(8);
    volatile unsigned index = 3;
    volatile int bad = values[index];
    (void)bad;
    std::cout << 0 << '\n';
}
```

`cpf test --debug` prints `debug build: time and memory limits are off`
(with a note that explicit profile limits still apply), then puts the finding
before the test result and any output comparison. It catches the invalid subscript and names the library or
sanitizer finding. Full stderr remains in the run's files. Debug runs ignore
inherited time and memory limits and use a generous hang deadline; use a
normal run when assessing speed. `--deadline` still overrides the safety
deadline. `cpf doctor` checks the installed C++ debug toolchain.

![Debug catches an out-of-bounds read](images/generated/debug.svg)
