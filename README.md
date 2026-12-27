# cpforge (`cpf`)

cpforge is a Rust command-line workspace for competitive programming. It
manages problems and tests, builds and runs batch solutions under explicit
limits, compares outputs, and supports custom checkers, validators, scored
problems, subtasks, file-based input/output (automatically recorded when fetching
Codeforces, USACO and infoarena problems), output-only and two-pass
problems, and seeded stress testing.

## Current status

Early development. The following commands are implemented:

- Workspace and selection: `init`, `layout`, `add`, `current`, `switch`.
- Work tabs: keep up to nine problems or workspace contests with `cpf tabs`.
- Terminal interface: [`ui`](docs/commands.md#terminal-interface) for the workspace,
  test reports and diffs, live test jobs, editor and source-copy submission
  (default `ui` feature). History and comparison headers include problem titles
  when available, clipped to fit the screen.
- Build and execution: `build`, `test`, `run`, `cmd`, with optional
  [build reuse, `cache clear` and `prune`](docs/commands.md#build-reuse-and-cache-maintenance).
- [Resource limits](docs/judging.md#resource-limits): Linux cgroup v2 memory/pids
  and CPU time; macOS sampled physical-footprint memory limits.
- [Subtasks/groups](docs/judging.md#subtasks-and-groups) with min/mean scoring and
  `requires`, plus [per-test checker overrides](docs/judging.md#per-test-checker-overrides).
- [Output-only](docs/judging.md#output-only-problems) file sets and
  [two-pass](docs/judging.md#two-pass-problems) solutions with an optional bridge.
- Test catalogs: `test add`, `test register`, `test ls`, `test enable`,
  `test disable`, including `test add --from-stress`.
- Stress testing: `stress` searches, `--replay`, `--replay-binaries`,
  `stress ls`, and [bounded size-guided shrinking](docs/commands.md#stress-testing).
- Fetching: AtCoder problems and contests, CSES problemset tasks, sections
  and public numbered contests, Codeforces public HTML problems, contests
  and gyms, Kattis (public problems, contest problem and instance aliases; statement HTML),
  yukicoder (`yukicoder.me` numbered problems and contests),
  DMOJ (`dmoj.ca` problem HTML, synthetic fixture coverage),
  laptrinhonline.club (a DMOJ instance; free-text sample labels; synthetic fixtures),
  MCPT (`mcpt.ca`, token `mcpt`; shared DMOJ fork profile; saved HTML supported; excluded from unattended live smoke),
  HUSC (`coder.husc.edu.vn`, token `husc`; custom fl-theme text statements; PDF-only statements refused),
  KOI Study (`koistudy.net/prob_page?NO=<n>`, token `koistudy`; Rhymix JSON statement and Korean sample markers; synthetic fixtures),
  Dotcpp (`www.dotcpp.com/oj/problem<n>.html`, C语言网 UTF-8 HTML; synthetic fixtures),
  infoarena (`infoarena.ro/problema/<slug>`, wiki HTML and file-I/O names; synthetic fixtures),
  EOJ (`acm.ecnu.edu.cn/problem/<n>/`, token `ecnu`; synthetic HTML fixtures),
  Acepta el Reto (`aceptaelreto.com/problem/statement.php?id=<n>`, Spanish one-page HTML; synthetic fixtures),
  Jutge (`jutge.org/problems/P10047_en`, token `jutge`; classic P problems, language-independent identities; synthetic pandoc fixtures),
  Timus (`acm.timus.ru` archive problems), POJ (`poj.org`, plain HTTP; synthetic fixtures),
  HackerRank (`www.hackerrank.com` practice challenges; embedded JSON and HTML samples),
  HackerEarth (`www.hackerearth.com` practice problems; server-rendered HTML; synthetic fixtures),
  Algotester (`algotester.com` archive problems; English HTML and table samples; synthetic fixtures),
  acmp (`acmp.ru` numbered problems; strict Windows-1251 HTML and table samples),
  Baekjoon (`acmicpc.net/problem/<n>`, numbered problems and HTML samples),
  SPOJ (`www.spoj.com/problems/<CODE>/`, uppercase codes; synthetic HTML fixtures),
  Eolymp (`eolymp.com/problems/<n>`, Flight JSON and raw sample files),
  oj.uz (`oj.uz/problem/view/<ID>`, page metadata and optional attachment ZIP samples; PDFs never fetched),
  Szkopuł (`szkopul.edu.pl` problemset; Polish HTML preferred, English fallback
  for PDFs; PDF-only problems recorded without samples, PDFs never fetched),
  Luogu (`www.luogu.com.cn/problem/<pid>`, embedded JSON samples),
  Quera (`quera.org/problemset/<pk>`, embedded Markdown samples),
  LibreOJ (`loj.ac/p/<n>`, read-only public POST API and sample bytes),
  AOJ (public JSON metadata and exact samples, synthetic description fixtures),
  Project Euler (`projecteuler.net` answer-only metadata, synthetic fixtures),
  QOJ (`qoj.ac` metadata and samples from attachments ZIPs; PDFs never fetched),
  Universal Cup (`contest.ucup.ac` public contests and problems; shared QOJ parser and sample ZIPs),
  UOJ (`uoj.ac` statement metadata and exact sample ZIP bytes; PDFs never fetched),
  USACO (`usaco.org` contest problems, including file I/O),
  NTHU OJ (`acm.cs.nthu.edu.tw/problem/<n>/`, token `nthu`; one-page HTML, case-limit maxima and textarea samples),
  TIOJ (HTML limits and numbered sample panels),
  NTUCPC (`oj.ntucpc.org` problems through the TIOJ parser and labelled contest task lists),
  Toph (`toph.co/p/<slug>`, KaTeX statements and labelled contest lists; synthetic edge fixtures, real pages private),
  MatCom Online Grader (`matcomgrader.com` problems and labelled contest lists; synthetic edge fixtures, real pages private; excluded from unattended live smoke),
  NZOI Training (`train.nzoi.org.nz/problems/<n>`, header limits and highlighted sample lists; synthetic fixtures),
  CodeChef (public PRACTICE JSON API; HTML statements never requested),
  Informatics (`informatics.msk.ru` public JSON API; 10 s spacing; synthetic fixtures),
  ZeroJudge (public problem JSON API),
  Library Checker (official REST API and public bucket),
  safe refetching, offline HTTP cache, saved browser pages with `fetch --from-html`
  for single-page HTML adapters (including challenge-blocked SPOJ, DMOJ and Project Euler), JSON
  output and history. Library Checker also downloads `checker.cpp` and
  prints a `[check]` snippet to paste; supply `testlib.h` yourself.
  Request spacing and cooldowns are shared across `cpf` processes.
- Recognised (no parser yet): HackerRank contest challenges, HackerEarth challenge problems, CSAcademy,
  Hacker Cup, Code Jam, Kick Start, HDU, VNOJ,
  LightOJ, UVa, Live Archive and Codeforces EDU.
  Fetch creates a placeholder after flag or terminal approval, with zero requests.
- Contest discovery: `cpf contests atcoder` / `codeforces` opens a terminal
  picker with live queries, background archive paging and task selection;
  piped output and `--json` keep the scriptable listing.
- Organisation: `ls`, `ls --contests`, `ls --archived`, workspace and
  archive `search` with `--root`, `tag`, `untag`, `mark`, `notes`, and
  `status` with filters. Shared fuzzy queries (`-q`, UI `/`, switch picker)
  combine words, fields, negation, parentheses and OR with stable ranking.
- Archiving: conservative problem and contest snapshots, cleanup with
  trash, quarantine or deletion, exports with `--cleanup keep`, recovery
  with `--resume` and `--close`, and `restore`.
- Submission: `submit-prep` source copy on every OS, stage jobs with
  artifact testing outside the workspace on Linux and macOS, immutable
  versions, `--copy`, and submission staleness in `status`. The artifact
  test's [isolation limits](docs/contracts/submit.md#12-what-it-narrows-scope-changes-design-ratification)
  include absolute imports/includes and inherited environment variables.
- Configuration and maintenance: `config show/check/paths`, `doctor`,
  `clean`, `adopt`, `ignore`, `gitignore`, `fsck`.

Process execution is supported and tested in CI on Linux and macOS. On
Windows, job commands (`build`, `test`, `interactor-test`, `run`, `cmd`, `stress` and
`submit-prep` stage mode) refuse with exit status 10. Fetching, organisation,
archiving, `stress ls`, promotion of saved failures to tests, and source-copy
`submit-prep` (including `--copy`) work on every OS.

Batch, interactive and two-pass stress searches reuse judges and validators,
build each role once,
and save up to 20 failures per job under the problem's `stress/failures/`
directory, with evidence and preserved programs within fixed size caps.
Replay uses current sources or verified preserved programs. Format-2 interactive
transcripts support diagnostic [playback](docs/commands.md#transcript-playback)
with `--replay-transcript` and optional `--eager` feeding.

`cpf test` judges interactive problems on Linux and macOS using connected
solution/interactor sessions and optional follow-up checkers. Relay sessions
retain transcripts for failures; passing sessions remove them.
`cpf interactor-test` checks declared good and bad solutions with the same
judging and keeps a separate report for each solution.
`cpf test --watch` reruns tests after input changes until Ctrl-C.
`cpf test --rerun <job>` repeats failed sessions with their recorded seeds.
Interactive stress runs the brute and candidate in separate sessions with the
same input and seeds. Saved failures include transcripts and extracted `tout`;
`test add --from-stress` registers their input without an answer. Interactive
submission artifacts are tested in sessions with the interactor.
CSES collections and login-only contests are not supported. Codeforces is
best effort: public HTML only, no cookies or API. For blocked pages or gym
statements available only as attachments, add samples with `cpf test add`;
Codeforces attachments are never downloaded or parsed.

CI runs on Linux, macOS and Windows. The supervisor runs the user's own
programs; it is not a security sandbox. See the [roadmap](ROADMAP.md) for
completed work, planned milestones and known caveats.

## Build and test

Requires Rust 1.88 or later (edition 2024) and the platform's native linker.
From the repository root:

```sh
cargo build --workspace --locked
cargo test --workspace --all-targets --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

The CLI binary is `target/debug/cpf`. Building/testing the whole workspace
also builds the test fixture binary; see its [harness documentation](crates/cpf-fixture/README.md)
for individual test invocations. CI provisions C++, Python 3.12 and JDK 21
for workflow validation.

The separate [live smoke workflow](.github/workflows/live-smoke.yml) runs
weekly and by manual dispatch. It builds the release `cpf` without test hooks
and fetches a deterministic subset of fixed, old problems selected by the UTC
ISO week number. The corpus covers forty-four wire hosts, including oj.uz and its attachment host;
the full corpus reserves 56/58 requests with one/two Library Checker examples;
all adapters run within three ordinary weeks (at most five over a 53-week year
boundary). `--adapters boj,aoj` or the workflow's `adapters` input selects a
manual subset. Each run uses a temporary workspace with fresh permits and
requires recognized pages and valid samples where supplied (Project Euler and
oj.uz metadata-only/grader tasks may have zero pairs).
Reservations count all metadata and sample requests: Library Checker `3+2N`,
QOJ/UOJ/Universal Cup up to 3, AOJ 2, oj.uz up to 2, Szkopuł up to 2 and HackerEarth practice 2 (legacy GET and redirect). The dispatcher enforces
the remaining budget, so redirects and retries cannot exceed 24 wire requests.
Its single `live-smoke` concurrency group serializes runs across branches.
This workflow is advisory and must never be a required check in branch
protection or a ruleset. Failures open or comment on one `live-smoke` issue
per failure class; only the issue-reporting job can write issues.

Ordinary CI runs the smoke script's counting, classification, sample checks
and issue-deduplication tests offline:

```sh
python3 -B -m unittest discover -s scripts -p 'test_live_smoke.py'
```

The [script](scripts/live_smoke.py) names the fixed problems in `PROBLEMS`.
Its `run --cpf <release-binary>` command contacts the real sites; public
parser tests use synthetic fixtures and replay transport instead (sites
contract §9.1). CI also runs real-page parser tests from a private encrypted
fixture bundle ([sites contract §9.3](docs/contracts/sites.md#93-private-bundle)),
except on fork pull requests. Smoke failure classes are `site_unreachable`
(including login, challenge, rate-limit and unavailable-task responses), `unrecognized_page`,
`parser_failure` (including missing samples), and `request_budget`.
`workflow_failure` covers build, invocation or diagnostic failures. Issue
titles start with `[live-smoke] <class>:`; a subsequent failure comments on
the open issue with that prefix. Run logs contain counts and classifications,
never page bodies or sample contents.

The `storage-test-hooks` feature exposes deterministic failure injection for
storage integration tests. It is disabled by default; `--all-features` includes
these hooks even in non-test builds. The crate is unpublished, and production
builds should leave this feature disabled.

## Declared platform floor

| Platform | Targets | Minimum |
|---|---|---|
| Linux | `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu` | kernel 5.4, glibc 2.28 |
| macOS | `aarch64-apple-darwin`, `x86_64-apple-darwin` | macOS 13 |
| Windows | `x86_64-pc-windows-msvc` | Windows 10 1809 / Server 2019 |

These are declared minimums, not verified minimum-version environments.
Required facilities are probed at runtime; missing facilities produce a
reported fallback or a clean error as specified by the execution contract.

## Documentation

Start with the [user guide](https://jcg9129.github.io/cpforge/) for installation,
your first solution, and the terminal interface.

The designs describe intended behavior; they are not a list of implemented
CLI features. The command guide describes current availability.

- [Roadmap and implementation status](ROADMAP.md)
- [Overall design](docs/design.md)
- [Checkers and interactors](docs/design-checkers.md)
- [Managed workspaces](docs/design-workspace.md)
- [Command guide and availability](docs/commands.md)
- [Configuring judging](docs/judging.md)
- [Configuration inspection (`cpf config`, `cpf doctor`)](docs/config-inspection.md)
- [Comparator specification](docs/compare-spec.md)
- [Execution contract](docs/contracts/execution.md)
- [Storage contract](docs/contracts/storage.md)
- [Configuration and commands contract](docs/contracts/config.md)
- [Sites and HTTP contract](docs/contracts/sites.md)
- [Archive contract](docs/contracts/archive.md)
- [Stress contract](docs/contracts/stress.md)
- [Submission contract](docs/contracts/submit.md)
- [Report contract](docs/contracts/report.md)

## Usage

Create a workspace and a local problem, then select it:

```sh
cpf init .
cpf add sum --language cpp
cpf switch sum
cpf edit
cpf config show
```

Set `active = "active"` in the `[workspace]` table of `cpforge.toml` to edit `active/main.cpp` for the selected problem.
`cpf switch` re-points the link to the mapped problem directory (Unix;
Windows support comes later).

Supply the solution sources named by the effective configuration; `add`
creates a source file only when a template is configured. Register an
existing input and answer (paths are relative to the current directory),
then run the tests:

```sh
cpf test register problems/local/sum/tests/example.in --answer problems/local/sum/tests/example.ans
cpf test
cpf test --case example
cpf run
cpf status
```

`cpf test` builds and judges enabled tests; `--case` selects exact test ids,
including disabled ones on ordinary batch/interactive problems. `cpf run`
builds and runs once with console I/O.
See [configuring judging](docs/judging.md) for comparators, checkers,
validators, answers, group scores, resource limits and problem kinds. With
`[stress]` configured in `problem.toml`, `cpf stress` searches for failures; the
[command guide](docs/commands.md#stress-testing) covers replay and promotion.

Build reuse and size-guided shrinking are opt-in (shrinking needs generator
size settings); playback selects a retained failed interactive session.
Add `--replay-binaries` to use its retained solution, including Python/Java,
on the OS/architecture recorded in the selected solution run's spec. Older
jobs without that evidence still require matching native executable headers:

```sh
cpf test --cache
cpf stress --shrink --shrink-attempts 64 --shrink-time 30s
cpf test --replay-transcript <job>/<test-id> --eager
cpf cache clear
cpf prune
```

Fetch a remote problem by URL, then refetch it by its recorded identity:

```sh
cpf fetch https://atcoder.jp/contests/abc086/tasks/abc086_a
cpf fetch atcoder:abc086_a
cpf fetch https://codeforces.com/contest/1950 --only A
cpf fetch https://open.kattis.com/problems/hello
cpf fetch https://yukicoder.me/problems/no/1
cpf fetch https://dmoj.ca/problem/aplusb
cpf fetch "https://acm.timus.ru/problem.aspx?space=1&num=1000"
cpf fetch "http://poj.org/problem?id=1000"
cpf fetch https://www.hackerearth.com/problem/algorithm/toggle-string/
cpf fetch https://acm.ecnu.edu.cn/problem/1/
cpf fetch "https://usaco.org/index.php?page=viewproblem2&cpid=1444"
cpf fetch https://acmicpc.net/problem/1000
cpf fetch https://www.spoj.com/problems/TEST/
cpf fetch https://eolymp.com/problems/1
cpf fetch https://oj.uz/problem/view/APIO14_palindrome
cpf fetch https://www.luogu.com.cn/problem/P1001
cpf fetch https://quera.org/problemset/368743
cpf fetch "https://contest.ucup.ac/contest/4937" --only A
cpf fetch "https://szkopul.edu.pl/problemset/problem/18l/site/?key=statement"
cpf fetch "https://projecteuler.net/problem=1"
cpf fetch "https://onlinejudge.u-aizu.ac.jp/problems/ITP1_2_A"
cpf fetch https://judge.yosupo.jp/problem/aplusb
cpf fetch https://yukicoder.me/contests/456 --only A
```

Snapshot the local problem `sum` into an archive root without removing it
(`--cleanup keep`), then restore a copy from the printed snapshot path:

```sh
cpf archive sum --cleanup keep --to ~/cp-archive --apply
cpf restore <snapshot-path> --into sum-copy
```

## Test catalogs

For an existing selected problem, `cpf test ls` lists registered tests, then
unregistered `*.in` candidates and stray `*.ans` files. It reads without a
workspace lock or recovery and reports invalid catalogs and unhealthy files.
The output is for people and is not a stable machine format. A named answer
is shown as `present` with a separate health error if it cannot be used;
`empty` requires a healthy zero-byte file, and `absent` means no answer was
registered.

`cpf test register tests/example.in` registers an existing input, using its
sibling `example.ans` if present and reporting that choice on stderr. Use
`--no-answer` to omit it, `--answer <file>` to choose one, or `--id <id>` when
the stem is invalid or already taken. Relative paths are resolved lexically
from the **current directory**, including when `--problem` selects a
different problem; absolute paths are also accepted for the same lexical
destination. There is no fallback to paths relative to that problem:
from the workspace root, for example, use
`cpf --problem A test register problems/local/A/tests/example.in`. Files can be
links to regular data; registration never copies or changes them.

`cpf test add --input <file> [--answer <file>]` copies a new custom test and
prints its id (`custom-1`, `custom-2`, ...). Omit `--answer` for no reference
answer; an empty answer file is a present, empty answer. Either source may
be `-` for stdin, but both cannot be stdin. Paths are relative to the current
directory and may name streams, including FIFOs and links. Both sources are
captured with bounded memory in private OS temporary files before locking;
read errors publish nothing. Captures are removed on normal exit, including
failure; a crash can leave them for OS cleanup.

Published test files are never overwritten or deleted. A failure after input
publication reports the committed paths, that they are not registered, and
the failing step and cause. `cpf test ls` shows unregistered inputs as
candidates; a retry may allocate the next number. A durability warning means
the publication committed and the transaction continued.

`cpf test enable <id>` and `cpf test disable <id>` change registered entries
by exact id spelling. Discovery does not register or run files. Bare
`cpf test` builds the solution and judges enabled tests using frozen copies
of the inputs and answers.

Catalogs use ordered `[[test]]` tables; omit the tables for an empty catalog.
Discovery recognizes the literal lowercase `.in` and `.ans` suffixes and
pairs siblings by exact stem spelling; `register` infers a sibling the same
way and records every path with its exact on-disk spelling, refusing a name
that a case-insensitive filesystem would only match by case. A sibling already
named by an entry is not offered with a candidate. Collision keys still exclude paths
already reserved by either catalog role and determine candidate ordering
(with exact spelling breaking ties). Invalid portable filenames are reported
as diagnostics instead of offered for registration. These spelling choices
make discovery deterministic even on filesystems that distinguish case.

New workspaces use per-site folders, recorded in tool-owned
`.cpforge/layout.toml`. Remote problems live in
`problems/atcoder/abc086_a`, `problems/cses/1068`,
`problems/codeforces/1950-a`, `problems/kattis/hello`,
`problems/yukicoder/1`, `problems/dmoj/aplusb`, `problems/laptrinhonline/tichpxmst`, `problems/mcpt/<code>`, `problems/husc/free002`, `problems/timus/1000`, `problems/poj/1000`, `problems/hackerearth/toggle-string`, `problems/hackerrank/simple-array-sum`, `problems/infoarena/suma`, `problems/dotcpp/1000`, `problems/koistudy/1`, `problems/ecnu/1`, `problems/aceptaelreto/100`, `problems/jutge/P10047`, `problems/acmp/1`, `problems/usaco/1444`, `problems/projecteuler/1`, `problems/librarychecker/aplusb`, `problems/boj/1000`, `problems/spoj/TEST`, `problems/eolymp/1`, `problems/ojuz/APIO14_palindrome`, `problems/tioj/1001`, `problems/nzoi/1040`, `problems/toph/<slug>`, `problems/matcom/<id>`, `problems/codechef/FLOW001`, `problems/zerojudge/a001`, `problems/informatics/1`, `problems/luogu/P1001`, `problems/quera/368743`, `problems/loj/1`, `problems/ucup/28900`, `problems/szkopul/18l` and `problems/aoj/ITP1_2_A`; local problems live in
`problems/local/sum`. Contests use the same grouping. Keys and references
stay unchanged (`atcoder:abc086_a`, `atcoder-abc086_a`, `local:sum`,
`contest/A`); there is no site/native reference syntax. Active links, fetch,
archive/restore and readers follow the selected layout.

Existing workspaces stay flat until migrated. Preview the moves with
`cpf layout site`, then use `cpf layout site --apply` to migrate (or `flat`
to move back). Migration uses same-filesystem renames and resumes after an
interruption. `cpf layout` and `cpf doctor` print the selected layout.
Rerunning `cpf init` preserves existing configuration and layout; an absent
record means flat.

## License

Licensed under either the [MIT License](LICENSE-MIT) or the
[Apache License, Version 2.0](LICENSE-APACHE), at your option.

Copyright (c) 2026 José Carlos.
