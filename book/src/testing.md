# Run and test solutions

Test a local sum solution against your own input. In `problems/local/sum/`,
write the addition solution from quick start to `main.py`. Create `input.txt`
with `1 2` and `answer.txt` with `3`, each ending with a newline. Register them:

```sh
cpf test register input.txt --answer answer.txt --id small
cpf test ls
```

![The registered test catalog](images/generated/catalog.svg)

`tests.toml` is the catalog. A file in the directory does not run until it is
registered. `test register` keeps existing files in place; its paths are
relative to your current directory. `cpf test add --input input.txt --answer
answer.txt` instead copies bytes into tool-owned custom test files and assigns
an id. Omit `--answer` only when you intend to run without verifying output.
`test ls` shows registered tests, candidates and strays.

Run one test, with up to two tests in parallel:

```sh
cpf test --case small --jobs 2
```

![One selected test passes](images/generated/testing.svg)

Without `--case`, cpf runs enabled catalog tests. Repeat `--case` to select
several ids. On ordinary batch problems an explicit case can select a
disabled test; grouped and output-only problems refuse disabled cases.
`cpf test disable small` keeps a test but skips it by default;
`cpf test enable small` restores it.

`OK` means the judge accepts. `WA` means wrong answer; `PE` means presentation
error. `TLE`, `MLE`, `OLE` and `RE` describe time, memory, output and runtime
failures. `CE` means a build fails. `CHECKER-FAILED` means the judge cannot
decide. An unchecked test has no verified answer. Read diagnostics as well as
the verdict. Exit 0 means success, 1 a solution failure, 3 a build failure,
4 incomplete verification, and 5 a judging failure.
The [exit table](troubleshooting.md) covers other errors.

Use `cpf run` to type input into a single run. It builds and connects your
terminal directly to the solution. End input with Ctrl-D on Unix when needed.
It does not compare output with a registered answer. Use `cpf test` for that.

Set `[config.run] deadline_s = "2s"` in `problem.toml` for a local wall
deadline, or override it once with `cpf test --deadline 2s`.
Published site limits are metadata; they do not install CPU or memory limits.
Use [judging](judging.md) to choose host-supported limits. `--jobs` accepts
1–4; parallel runs can inflate wall time, so use one job for timing work.

Use `cpf test --watch` to rerun after relevant source, config or test changes.
Ctrl-C stops the watch. It keeps its initial problem even if you switch
elsewhere. `cpf ui` also has a watch toggle.

The build cache reuses supported builds when their captured inputs match.
Use `--no-cache` to bypass it or `cpf cache clear` to remove reusable builds.
External headers, libraries and host state are not all in the key. Bypass or
clear the cache after those change. Python's built-in profile has no build
stage. See [build reuse](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#build-reuse-and-cache-maintenance).
Next, [choose a judge](judging.md) when plain comparison is insufficient.
