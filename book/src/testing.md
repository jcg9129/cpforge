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
id. Omit `--answer` only when you intend to run without verifying output. In `cpf ui`, **Actions → Add test…** on the Problem screen
takes the input and expected output as text or files, with no command to type.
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
Parallel runs can inflate wall time; use one job for timing work.

## Step through with a debugger

Use `cpf debug` when you want to pause on a line, step through your solution,
and inspect variables:

```sh
cpf debug --case small
```

cpf builds C++ with `-O0 -g`, opens gdb on Linux (lldb if gdb is missing),
lldb on macOS, or MinGW gdb on Windows, and waits for your commands. It does
not run the solution yet. For example, type `b main.cpp:7`, then `r`.
The selected test supplies the program's input; your terminal supplies debugger
commands. Ctrl-C pauses a running program. There is no deadline or CPF time,
memory or output limit; quit the debugger when finished.

| Task | gdb | lldb |
|---|---|---|
| Break at a line or function | `b main.cpp:7`, `b main` | `b main.cpp:7`, `b main` |
| Run / continue | `r` / `c` | `r` / `c` |
| Next line / step into / finish function | `n` / `s` / `finish` | `n` / `s` / `finish` |
| Print an expression | `p value`, `p values[0]` | `p value`, `p values[0]` |
| Show local variables | `info locals` | `frame variable` (or `v`) |
| Stop when a variable changes | `watch value` | `watchpoint set variable value` |
| Show the call stack | `bt` | `bt` |
| Quit | `q` | `q` |

`std::vector`, `std::map` and `std::string` display readably with the GCC
libstdc++ formatters available in current gdb and lldb installations.
Set a watchpoint after the variable comes into scope.

Use `--input path/to/input.txt` for a file, `--stress-failure` for the latest
saved counterexample, or omit all input options to let the program read your
terminal. These options are mutually exclusive. `--submission` selects the
current prepared, inlined file; prepare it first with `cpf submit-prep`.
Breakpoints then refer to that prepared file. Interactive problems are not
supported yet.

Choose a debugger explicitly with `--debugger gdb` or `--debugger lldb`.
`cpf doctor` prints which debugger would be used. If missing, install the
`gdb` or `lldb` package on Linux, run `xcode-select --install` on macOS,
or install MinGW gdb on Windows.

Python solutions open `python3 -m pdb` (`python` on Windows), without a build.
Use `b 7`, `c`, `n`, `s`, `r` (return from a function), `p value`, `where`,
and `q`. With selected input, cpf keeps pdb commands on the terminal and
connects only the program's input to the file.

The built-in `debugger` profile is explicitly defined, independently of your
usual C++ build: `g++ -std=gnu++23 -O0 -g -Wall …`. To match a workspace
compiler, defines or include paths, override its complete argv:

```toml
[languages.cpp.profiles.debugger.build]
argv = ["g++", "-std=gnu++23", "-O0", "-g", "-I/absolute/path/to/headers", "{sources}", "-o", "{artifact}"]
```

cpf adds source prefix maps so file and line breakpoints refer to your real
source files, even though compilation uses a session copy. Each session builds
afresh (`--no-cache` is accepted), keeps its artifact until the debugger exits,
and then removes the session. Custom debugger argv templates can be set with `[debugger] argv = [...]`
or `[languages.cpp.debugger] argv = [...]`; they accept `{artifact}` and
`{input}` placeholders. A template using `{input}` needs selected input.

## Judge limits

Fetched problems keep the site’s published time and memory limits in
`problem.toml`. The UI shows these as `Judge: 1 s · 256 MiB`. An unpublished
limit says **not published**; a local stop deadline is labelled separately.

Both policies default to `warn`. After each solution run, cpf compares CPU
time (user + system) with the published time, and reported peak memory with
the published memory. When CPU accounting is unavailable, it compares wall
time and labels that fallback. Measurements can differ from the site’s
accounting. Warnings keep the verdict, appear in a group at the end of
`cpf test`, and are saved in schema-4 reports and marked in the UI. Missing
memory accounting produces one notice for the command.

Choose each policy independently in user config, workspace `cpforge.toml`,
or `[config.judge_limits]` in `problem.toml`:

```toml
[judge_limits]
time = "warn"       # off | warn | enforce
memory = "warn"
```

For one run, `cpf test --judge-limits enforce` sets both;
`cpf test --judge-time off --judge-memory enforce` enforces memory alone.
The specific flags win over the combined flag, and all three win over config.
`off` disables both comparison and judge enforcement for that kind. No
published limit means there is nothing to compare or enforce.

Time enforcement sets the solution’s wall stop to the exact published
milliseconds. An explicit CLI `--deadline` still wins; the report records
which source applied. CPU-time warnings remain advisory in enforce mode.
Memory enforcement uses delegated cgroup v2 on Linux and sampled physical
memory on macOS. Without delegation, or on Windows, it falls back to warnings
and says why once. A smaller explicit limit of the same mechanism wins, and
the report retains both requests. Judge memory never uses virtual
`address_space` limits. `cpf doctor` reports local enforcement support.

Judge limits apply only to the solution, including stress iterations and
the solution side of interactive tests. Interactor deadlines retain their
local base and allowance when judge time changes the solution stop. Brute
force, generators, validators,
checkers and interactors keep their own configured settings. Debug profiles
disable judge enforcement and warnings; debug measurements are unsuitable
for comparison with published limits. Explicit local `limits` and
`deadline_s` settings continue to work; see [judging](judging.md).

| Option | Effect |
|---|---|
| `--case ID` | Select a test id; repeat to select more. |
| `--jobs N` | Run 1–4 tests at once. |
| `--deadline 2s` | Override the local wall deadline for one run. |
| `--judge-limits MODE` | Set both judge policies: `off`, `warn` or `enforce`. |
| `--judge-time MODE` / `--judge-memory MODE` | Set each policy independently. |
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
