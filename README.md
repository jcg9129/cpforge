# cpforge (`cpf`)

A command-line workspace for competitive programming. `cpf` fetches problems
and their samples, builds and tests your solutions under time and memory
limits, finds failing inputs by stress testing, and prepares the file you
submit.

> **Status:** preview releases. Everything works on Linux and macOS. On
> Windows, fetching, organising, archiving and source-copy submission work;
> commands that run programs do not yet.

**[User guide](https://jcg9129.github.io/cpforge/)** ·
[Install](https://jcg9129.github.io/cpforge/installation.html) ·
[Releases](https://github.com/jcg9129/cpforge/releases) ·
[Command reference](docs/commands.md) ·
[Roadmap](ROADMAP.md)

## Quick start

```sh
cpf init .
cpf fetch https://codeforces.com/contest/1950/problem/A --switch
cpf edit          # opens the solution in your editor
cpf test          # builds and runs every sample
cpf submit-prep   # tests the file you will submit and records it
```

Prefer a full-screen view? `cpf ui` shows your problems, test results, diffs
and live runs.

## Features

**Testing**

- Builds C++, Python, Java or any configured language, and runs every test
  with time and memory limits (cgroups on Linux, sampled memory on macOS).
- Exact, token, line and floating-point comparison, custom and testlib
  checkers, and input validators.
- Interactive problems, two-pass problems, output-only problems and file
  input/output.
- Subtasks and scored groups, with `min` or `mean` scoring and dependencies.
- `--debug` builds with sanitizers and names the cause of a crash.
- `--watch` reruns the tests whenever you save.

**Finding bugs**

- `cpf stress` compares your solution with a brute force on generated
  inputs, and can shrink a failing input to a small one.
- Failures are saved with their evidence and can become regular tests.
- Interactive sessions keep a transcript you can replay step by step.

**Problems and workspaces**

- Fetches problems and whole contests from 40+ judges (see below), or
  receives them from the browser with `cpf listen` and Competitive Companion.
- Tags, notes, status, fuzzy search and work tabs to keep several problems
  at hand.
- Archives finished problems and contests, and restores them later.
- An `active` link that always points at the problem you are working on.

**Submitting**

- `cpf submit-prep` copies your source, or runs a tool that inlines your
  library, then tests the exact file you will submit.
- Every prepared submission is kept as an immutable version; `--copy` puts it
  on the clipboard and `--path` prints where it is.

**Comfort**

- Shell completions for bash, zsh and fish that know your problems and tests.
- Color themes and configurable keys in the terminal interface.
- `cpf doctor` checks your compilers and system support.

## Supported judges

AtCoder, Codeforces (contests and gyms), CSES, Kattis, yukicoder, Library
Checker, Luogu, QOJ, Universal Cup, UOJ, LibreOJ, Baekjoon, SPOJ, Timus,
USACO, CodeChef, DMOJ, Eolymp, oj.uz, AOJ and more.

<details>
<summary>All supported judges</summary>

AtCoder · Codeforces · CSES · Kattis · yukicoder · DMOJ · laptrinhonline.club ·
MCPT · HUSC (`husc`) · KOI Study · Dotcpp · infoarena · EOJ · Acepta el Reto ·
Jutge · Timus · POJ · HackerRank · HackerEarth · Algotester · acmp · Baekjoon ·
SPOJ · Eolymp · oj.uz · Szkopuł · Luogu · Quera · LibreOJ · AOJ · Project Euler ·
QOJ · Universal Cup · UOJ · USACO · NTHU OJ · TIOJ · NTUCPC · Toph ·
MatCom Online Grader · NZOI Training · CodeChef · Informatics · ZeroJudge ·
Library Checker

Recognised without a parser yet (cpf creates an empty problem you fill in):
HackerRank contests, HackerEarth challenges, CSAcademy, Hacker Cup, Code Jam,
Kick Start, HDU, VNOJ, LightOJ, UVa, Live Archive and Codeforces EDU.

Details for each judge, including what is fetched and known limits, are in
the [fetching guide](https://jcg9129.github.io/cpforge/fetching.html) and the
[command reference](docs/commands.md).

</details>

Fetching uses public pages only, never your login, and spaces its requests
politely. For a page that blocks automated access, save it in your browser
and use `cpf fetch --from-html`.

## Platforms

| Platform | Targets | Minimum |
|---|---|---|
| Linux | `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | kernel 5.4, glibc 2.28 |
| macOS | `aarch64-apple-darwin`, `x86_64-apple-darwin` | macOS 13 |
| Windows | `x86_64-pc-windows-msvc` | Windows 10 1809 / Server 2019 |

These are declared minimums, not tested minimum environments. `cpf` checks
what the system supports when it runs and reports any fallback.

`cpf` runs your own programs. It limits their resources but is not a
security sandbox: run code you trust.

## Documentation

- [User guide](https://jcg9129.github.io/cpforge/): installation, first
  solution, every workflow
- [Command reference](docs/commands.md)
- [Configuring judging](docs/judging.md)
- [Configuration inspection](docs/config-inspection.md)
- [Roadmap and status](ROADMAP.md)

<details>
<summary>Design documents and contracts</summary>

The designs describe intended behaviour; the command reference describes what
is implemented.

- [Overall design](docs/design.md)
- [Checkers and interactors](docs/design-checkers.md)
- [Managed workspaces](docs/design-workspace.md)
- [Comparator specification](docs/compare-spec.md)
- Contracts: [execution](docs/contracts/execution.md) ·
  [storage](docs/contracts/storage.md) ·
  [configuration](docs/contracts/config.md) ·
  [sites and HTTP](docs/contracts/sites.md) ·
  [archive](docs/contracts/archive.md) ·
  [stress](docs/contracts/stress.md) ·
  [submission](docs/contracts/submit.md) ·
  [report](docs/contracts/report.md)

</details>

## Building from source

Requires Rust 1.88 or later.

```sh
cargo build --release --locked   # binary: target/release/cpf
cargo test --workspace --all-targets --locked
```

See [development](docs/development.md) for the full checks, test fixtures and
the live smoke workflow.

## License

Licensed under either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option.

Copyright (c) 2026 José Carlos.
