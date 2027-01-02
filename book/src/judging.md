# Choose how to judge

Check a sum solution with a custom checker and reject invalid test input.
Use the local `sum` problem with the `small` test from [testing](testing.md).
Write `checker.cpp` in the problem directory:

```cpp
#include <fstream>
#include <iterator>
#include <string>
#include <vector>

int main(int argc, char** argv) {
    if (argc < 6) return 3;
    std::ifstream actual(argv[2]), answer(argv[3]);
    std::ofstream report(argv[4]);
    if (!actual || !answer || !report) return 3;
    using Tokens = std::vector<std::string>;
    Tokens got{std::istream_iterator<std::string>(actual), {}};
    Tokens want{std::istream_iterator<std::string>(answer), {}};
    bool accepted = got == want;
    report << "<result outcome='" << (accepted ? "accepted" : "wrong-answer")
           << "'/>\n";
    return accepted ? 0 : 1;
}
```

This checker implements the testlib-style APPES result-file protocol directly;
it needs no `testlib.h`. Write `validator.cpp` beside it:

```cpp
#include <iostream>
#include <string>

int main() {
    long long a, b;
    std::string extra;
    if (!(std::cin >> a >> b) || (std::cin >> extra)) return 1;
    return -100 <= a && a <= 100 && -100 <= b && b <= 100 ? 0 : 1;
}
```

Merge this into `problem.toml`, beside `[problem]` and `[config]`:

```toml
[check]
kind = "checker"
checker = { sources = ["checker.cpp"], language = "cpp", profile = "testlib" }
validator = { sources = ["validator.cpp"], language = "cpp", profile = "simple" }
```

```sh
cpf test
```

![The validator and checker accept the sum test](images/generated/checker.svg)

The validator reads stdin first; exit 1 rejects invalid test data. The checker
receives input, output, answer, report paths and `-appes`. It writes an APPES
report to the fourth path argument and returns 0 for accepted, 1 for wrong
answer, or 3 for checker failure. The report must agree with the exit code.
Token comparison here permits different whitespace.

For ordinary problems, set `[check] kind = "compare"` and choose a comparator:

| Option | Effect |
|---|---|
| `[config] compare = { tokens = true }` | Compare tokens. |
| `[config] compare = { exact = true }` | Compare bytes. |
| `[config] compare = { lines = true }` | Compare lines. |
| A float tolerance table | Compare numbers with declared tolerances. |

A comparator needs a registered answer to verify output. A checker
also needs one unless you declare `answer = "none"` and design it to judge
without an answer.

For subtasks, declare groups under `[[check.groups]]` and enable group scoring.
Assign each enabled test to exactly one group, by id patterns or catalog
membership. Choose points, a `min` or `mean` policy, and optional `requires`
dependencies. An unmet dependency blocks credit. A partial case selection
does not automatically select prerequisites; the total can be incomplete.
Points checkers need an explicit points scoring mode and scale.

Set local limits in `[config.run]`. Linux can use delegated cgroup memory and
pids limits, address space and CPU time. macOS offers sampled memory; its CPU
limits remain unavailable. Unsupported explicit limits refuse with exit 7.
Use `cpf doctor` to inspect capabilities. These limits do not make execution
a sandbox.

For complete examples, overrides, output-only and two-pass problems, use the
[judging guide](https://github.com/jcg9129/cpforge/blob/main/docs/judging.md).
The [comparator specification](https://github.com/jcg9129/cpforge/blob/main/docs/compare-spec.md)
defines exact comparison rules. Next, [test an interactive solution](interactive.md).

## Published judge limits and local limits

[Judge limits](testing.md#judge-limits) default to warnings. Opt in to local
enforcement with `--judge-time enforce` and/or `--judge-memory enforce`.
These policies belong to the submitted solution. Every checker, validator
and interactor keeps its own local deadline and explicit `limits`.
The solution's judge wall stop is labelled with its source; `--deadline`
overrides it for that invocation. Linux judge memory uses delegated cgroup
v2, macOS uses sampled physical memory, and unavailable mechanisms fall back
to warnings. Explicit limits still apply, with the smaller memory value
winning when both requests use the same mechanism. Debug profiles suppress
judge policies, including warnings.
