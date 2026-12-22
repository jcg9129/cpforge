# Find a failing input

Find where a fast solution differs from a small reference solution. Start a
separate local `sum` batch problem with Python, as in [testing](testing.md).
Put the subtraction bug from quick start in `main.py` and the correct addition
solution in `brute.py`. Write this generator in `gen.py`:

```python
import sys
size, seed = map(int, sys.argv[1:])
print(size, 2)
```

The generator writes a test to stdout. cpf appends the seed as its last
argument. This example reads it but produces the same input for each seed.
Add a language for this generator to `cpforge.toml`:

```toml
[languages.generator]
extensions = ["gen"]
build = false

[languages.generator.run]
argv = ["python3", "-B", "{source}", "{size}"]
```

Add these settings beside `[problem]` and `[config]` in `problem.toml`:

```toml
[stress]
generator = { sources = ["gen.py"], language = "generator" }
brute = { sources = ["brute.py"], language = "python" }
size = { min = 1, max = 8 }
shrink_seeds = 0
```

```sh
cpf stress --seed 1 --iterations 1 --shrink
```

![Stress saves a wrong answer and tries smaller sizes](images/generated/stress.svg)

cpf runs the generator, then the brute and candidate. It uses the problem's
judge to check the candidate against the brute answer. Here subtraction fails
on the first iteration. cpf saves the input, outputs, seeds and failure id
under `stress/failures/`. Replace `FAILURE` below with that actual id:

```sh
cpf stress ls
cpf stress --replay FAILURE
cpf test add --from-stress FAILURE
cpf test
```

Replay rebuilds the current sources and uses the saved input and seeds.
Promotion copies a saved input and validated answer into the test catalog.
Fix `main.py`, then keep that test as a regression case. A replay that passes
does not prove a fix on other inputs. `--replay-binaries FAILURE` can run
preserved programs on a compatible host.

Shrinking changes the declared size and reruns the generator and judge. It
does not delete arbitrary input bytes. It seeks the same failure category;
that can be a different bug. A size range and `{size}` in the generator's
arguments are required. `--shrink-attempts` and `--shrink-time` bound the work.
`--iterations` and `--time` bound the search; `--keep-going` searches after a
failure, subject to the saved-failure cap.

For interactive stress, use a brute solution and `answer = "none"`; transcripts
are evidence, not outputs to compare. See the
[stress reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#stress-testing)
and [stress contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/stress.md).
Next, inspect these results in [the terminal interface](terminal.md).
