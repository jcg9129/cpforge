# Find a failing input, then fix it

Use the real AtCoder ABC086 A, **Product**, in a separate workspace with the
quick start's `default_language = "cpp"` setting:

```sh
cpf init
cpf fetch https://atcoder.jp/contests/abc086/tasks/abc086_a
cpf switch atcoder:abc086_a
```

The problem reads `a b`, where 1 ≤ a, b ≤ 10000, and asks for `Even` if their
product is even, otherwise `Odd`. Its limits are 2 sec and 256 MiB.
Write this plausible wrong solution in `problems/atcoder/abc086_a/main.cpp`:

```cpp
#include <iostream>

int main() {
    int a, b;
    std::cin >> a >> b;
    std::cout << (b % 2 == 0 ? "Even" : "Odd") << '\n';
}
```

It checks only the second number. Both published samples still pass:
`3 4` gives `Even`, and `1 21` gives `Odd`.

```sh
cpf test
```

![The wrong Product solution passes both samples](images/generated/stress-samples.svg)

Write `gen.cpp` in the problem directory:

```cpp
#include <iostream>
#include <random>
#include <string>

int main(int argc, char** argv) {
    if (argc != 3) return 1;
    unsigned size = std::stoul(argv[1]);
    if (size < 1 || size > 10000) return 1;
    std::mt19937 rng(static_cast<unsigned>(std::stoull(argv[2])));
    unsigned a = 1 + rng() % size;
    unsigned b = 1 + rng() % size;
    std::cout << a << ' ' << b << '\n';
}
```

cpf substitutes `{size}` and appends the seed as the last argument. A seeded
`std::mt19937` generates both values in [1, size]. Using its raw output with
modulo keeps this small demonstration repeatable across standard libraries.
Write a reference solution in `brute.cpp`:

```cpp
#include <iostream>

int main() {
    int a, b;
    std::cin >> a >> b;
    std::cout << (a * b % 2 == 0 ? "Even" : "Odd") << '\n';
}
```

Append a generator language to `cpforge.toml`. It compiles like the built-in
C++ language, and its run command passes the size to the generator; cpf
appends the seed after it:

```toml
[languages.cpp-gen]
artifacts = { file = "gen" }
[languages.cpp-gen.build]
argv = ["g++", "-std=gnu++23", "-O2", "-Wall", "{sources}", "-o", "{artifact}"]
[languages.cpp-gen.run]
argv = ["{artifact}", "{size}"]
```

Append this to the fetched `problem.toml`, preserving its existing tables:

```toml
[stress]
generator = { sources = ["gen.cpp"], language = "cpp-gen" }
brute = { sources = ["brute.cpp"], language = "cpp" }
size = { min = 1, max = 8 }
shrink_seeds = 0
```

![The size-aware C++ generator and stress configuration](images/generated/stress-config.svg)

Search at size 8 with a fixed seed, then try smaller declared sizes:

```sh
cpf stress --seed 5 --iterations 1 --shrink
```

![Stress finds a wrong answer and shrinks it](images/generated/stress.svg)

The first input is `4 7`: the brute force solution prints `Even`, but your solution prints
`Odd`. The result starts with `wrong answer at iteration 0, seed 5`, then
shows the shrunk size, expected and actual lines, and the workspace-relative
input path. It includes commands to replay the saved example and add it as
a test. Shrinking reruns the generator and judge at smaller sizes; it does
not delete arbitrary bytes or prove a globally minimal input. With this seed,
size 1 passes and size 2 reproduces the bug as `2 1`.

From the problem directory, replace `FAILURE` with the original saved id:

```sh
cat stress/failures/FAILURE-s/input
cat stress/failures/FAILURE-s/out/brute
cat stress/failures/FAILURE-s/out/candidate
```

![The shrunk input, expected answer and actual output](images/generated/stress-details.svg)

The three files contain the input, expected `Even`, and actual `Odd`, in
that order. Keep this case in the catalog:

```sh
cpf test add --from-stress FAILURE
```

![The saved failure is promoted to a regression test](images/generated/stress-promote.svg)

Repeating promotion prints the existing test id and adds nothing. Removing
that test from the catalog lets you promote the failure again.

Promotion resolves the original id to its committed shrunk child and copies
the input and validated answer into a catalog test. Fix `main.cpp` to match
`brute.cpp`, using `a * b % 2 == 0`. From the workspace root run:

```sh
cpf test
```

![Both samples and the promoted case pass](images/generated/stress-fixed.svg)

Run a bounded fresh search after the fix:

```sh
cpf stress --seed 5 --iterations 20 --no-iteration-progress
```

![Twenty deterministic iterations find no failure](images/generated/stress-clean.svg)

A clean result reads `no failure in 20 iterations (seeds 5–24, 3.20 s)`
(the measured time varies). Detailed counters remain in the JSON report.

`--no-iteration-progress` keeps this bounded search's output independent of
how often the progress timer fires. Passing these iterations is evidence for
the fix, not a proof. Use
`cpf stress ls` to list saved failures and `cpf stress --replay FAILURE` to
rebuild and replay one. `--replay-binaries FAILURE` uses retained programs
on a compatible host.

| Option | Effect |
|---|---|
| `--seed N` | Start with a reproducible seed. |
| `--iterations N` | Bound search iterations. |
| `--time DURATION` | Bound search time. |
| `--shrink` | Try smaller declared sizes after a failure. |
| `--shrink-attempts N` | Bound shrinking attempts. |
| `--shrink-time DURATION` | Bound shrinking time. |
| `--keep-going` | Search after a failure, up to the saved-failure cap. |

For interactive stress, use a brute solution and `answer = "none"`; transcripts
are evidence, not outputs to compare. See the
[stress reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#stress-testing)
and [stress contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/stress.md).
Next, inspect these results in [the terminal interface](terminal.md).

## Judge limits during stress

The [judge-limit policies](testing.md#judge-limits) apply to the candidate
solution in every iteration, including both passes and interactive solution
runs. Brute force, generator, validator, checker, bridge and interactor
programs keep their own limits. For example,
`cpf stress --judge-time off --judge-memory enforce` enforces the published
memory limit on the candidate while allowing a slow brute force oracle.
Warnings preserve the iteration result. The report keeps the number of runs
over judge limits and up to sixteen observation groups; further groups are
counted. Debug mode suppresses judge warnings and enforcement.
