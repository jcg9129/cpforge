# Choose how to judge

Check a sum solution with a custom checker and reject invalid test input.
Use the local `sum` problem with the `small` test from [testing](testing.md).
Write `checker.py` in the problem directory:

```python
import pathlib, sys
actual = pathlib.Path(sys.argv[2]).read_text().split()
answer = pathlib.Path(sys.argv[3]).read_text().split()
sys.exit(0 if actual == answer else 1)
```

Write `validator.py` beside it:

```python
import sys
a, b = map(int, sys.stdin.read().split())
sys.exit(0 if -100 <= a <= 100 and -100 <= b <= 100 else 1)
```

Merge this into `problem.toml`, beside `[problem]` and `[config]`:

```toml
[check]
kind = "checker"
checker = { sources = ["checker.py"], language = "python", profile = "simple" }
validator = { sources = ["validator.py"], language = "python", profile = "simple" }
```

```sh
cpf test
```

![The validator and checker accept the sum test](images/generated/checker.svg)

The validator runs first. Exit 1 means invalid test data. The checker receives
input, output and answer paths. Exit 0 accepts; 1 rejects. Other exits and
limits mean checker failure. A Python exception also exits 1, so this simple
checker can mislabel its own bug as wrong answer. Use a testlib checker when
you need a richer protocol. It must produce an APPES report that agrees with
its exit code. Supply your own tested `testlib.h`.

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
