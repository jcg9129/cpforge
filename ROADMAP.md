# Roadmap

cpforge is in early development. This file separates what is implemented from
what is planned. The design documents and contracts also describe behavior
that is not yet available. No milestone here promises a release date.

## Implemented: CLI foundation

Validated in CI on Linux and macOS:

- The process supervisor: spawn, observe and reap ownership, cancellation,
  deadlines, bounded output capture, a cleanup service and typed
  measurements.
- Interactive judging with connected solution/interactor sessions, optional
  follow-up checkers and failure transcripts; `cpf interactor-test` checks
  declared good and bad solutions.
- The job engine, with reports and the `--json` and `--events` outputs.
- The workspace commands: `init`, `add`, `current`, `switch`,
  `test add/register/ls/enable/disable`, `build`, `test`, `run`, `cmd`, `config`,
  `doctor`, `status`, `clean`, `adopt`, `ignore`, `gitignore` and `fsck`.

Also implemented:

- Judging with simple and testlib checkers and validators, answer files and
  scored problems.
- File-based input and output for batch problems.
- Subtasks/groups with weighted `min`/`mean` scoring, dependency graphs
  (`requires`), explicit catalog assignments and per-test checker overrides.
- Linux cgroup v2 memory accounting/limits and task-count limits, plus
  per-process CPU-time limits; macOS physical-footprint accounting and
  sampled group memory limits. `doctor` reports runtime availability.
- Optional deterministic-build reuse, `cpf cache clear` and `cpf prune`.
- Output-only file-set judging and local submission packaging.
- Two-pass (`run_twice`) judging with fresh solution processes, pass
  environment, optional testlib bridge, stress/replay and artifact testing.
- Seeded stress testing of batch, interactive and two-pass problems with
  `cpf stress`, saved failures,
  `cpf stress ls`, replay with current sources or preserved programs, and
  promotion with `cpf test add --from-stress`. Bounded size-guided shrinking
  saves improvements beside the original failure.
- Persistent multi-case sessions, recorded-seed reruns, format-3 transcripts
  and diagnostic playback against solutions and interactors, with preserved
  programs and optional `--eager`.
- Remote problem identities, tags, workflow status, notes, `cpf ls` with
  filters, `cpf ls --archived`, and `cpf search` across a workspace and
  archive roots, including `--root`.
- Real per-site workspace folders alongside the compatible flat layout:
  new workspaces default to site folders; `cpf layout [site|flat] [--apply]`
  previews or applies a journaled migration with roll-forward recovery.
  Selection, cwd discovery, scans, add/fetch/restore, archives, reports and
  active links use the mapping; durable keys and references stay unchanged.
- Fetching from AtCoder (problems and contests) and CSES (problemset tasks,
  sections and public numbered contests), and Codeforces (best-effort public
  HTML problems, contests and gyms; no cookies or API; manual fallback),
  Kattis (`open.kattis.com` problems from statement HTML),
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
  Project Euler (`projecteuler.net` answer-only metadata, using `output_only`),
  QOJ (`qoj.ac` metadata and samples from attachments ZIPs; PDFs never fetched),
  Universal Cup (`contest.ucup.ac` public contests and problems; shared QOJ parser and sample ZIPs),
  UOJ (`uoj.ac` statement metadata and exact sample ZIP bytes; PDFs never fetched),
  USACO (`usaco.org` stdin/stdout contest problems; file I/O is unsupported),
  NTHU OJ (`acm.cs.nthu.edu.tw/problem/<n>/`, token `nthu`; one-page HTML, case-limit maxima and textarea samples),
  TIOJ (HTML subtask limits and numbered samples),
  NTUCPC (`oj.ntucpc.org`, shared TIOJ problem parser and public contest Tasks panels),
  Toph (`toph.co` server-rendered KaTeX pages and labelled contest lists; synthetic edge fixtures, real pages private; excluded from unattended live smoke),
  MatCom Online Grader (`matcomgrader.com` problems and labelled contest lists; synthetic edge fixtures, real pages private; excluded from unattended live smoke),
  NZOI Training (`train.nzoi.org.nz` header limits and highlighted sample lists; synthetic fixtures),
  CodeChef (public PRACTICE JSON API, preserving canonical problem URLs),
  Informatics (`informatics.msk.ru` public JSON API; 10 s spacing; synthetic fixtures),
  ZeroJudge (public JSON problem API),
  and Library Checker (official REST API and public bucket),
  with offline HTTP caching, JSON
  output, history and status. Per-host request spacing and cooldowns are shared across `cpf`
  processes. Refetching never modifies or deletes a test file: an edited
  sample is kept and a changed upstream pair is stored beside it.
- Conservative problem and contest archive snapshots, exports, trash,
  quarantine and delete cleanup, `--resume`, `--close`, and restore.
  Fetching, organisation and archiving run on every OS.
- Source-copy submission on every OS; submit stage jobs on Linux and
  macOS with artifact testing outside the workspace, conservative cleanup
  and recovery, immutable versions, clipboard copying and submission
  staleness. The artifact test provides the
  [isolation guarantees and limits](docs/contracts/submit.md#12-what-it-narrows-scope-changes-design-ratification)
  documented for submission.

Limits of this version:

- On Windows, `build`, `test`, `interactor-test`, `run`, `cmd`, `stress` and
  `submit-prep` stage mode refuse with exit status 10 until a Windows supervisor exists.
  `stress ls`, saved-failure promotion and source-copy submission work.
- Seeded reruns use `cpf test --rerun <job>`; stress failures replay with saved seeds.

## Implemented: terminal interface (0.2)

- `cpf ui`: workspace, problem and live test screens; history and job
  comparison; a command palette with guided forms; stress failures, searches
  and promotion; interactive transcript timelines; fetch, archive, doctor and
  stage-submission flows; mouse input, ASCII mode and colour fallbacks. Every
  action runs `cpf` as a child process.
- `cpf test --watch` and watch mode in `cpf ui` rerun tests when their inputs
  change.

- `cpf test --jobs N` opts into concurrent test groups (1–4) with plan-order
  reports and resource-aware admission.

## Next

- Windows process supervisor (job commands currently refuse).

No release date is set.

## After that

- QOJ contests require login and remain unsupported; Universal Cup public
  dashboards use the shared contest selection path. UOJ contests and multi-file
  submissions remain future work.
- HackerEarth challenge problems still require a contest context and report `no_parser`; practice problems support fetching and saved HTML.
- More site adapters as parser fixtures allow (next: judges from the 2026-12-24
  reference survey with server-rendered statements).
- oj.uz real-page fixtures (synthetic page metadata and attachment ZIP coverage is in place).
- Eolymp real-page fixtures (current coverage uses synthetic Flight metadata
  and raw samples, written from scratch).
- Saved browser HTML (`cpf fetch --from-html`) provides a manual path for
  Cloudflare-blocked SPOJ and DMOJ, and for Project Euler when it answers with
  its Security Verification challenge; no challenge bypass or HTTP state is
  involved. Real-page fixture coverage below is still pending.
- SPOJ real-page fixtures (synthetic coverage follows Competitive Companion;
  `/problems/TEST/` returned a Cloudflare 403 challenge).
- DMOJ real-page fixtures (current coverage follows the open-source templates;
  real pages returned a Cloudflare challenge).

## Later

- Editor integration.
- Hardened isolation, automatic submission and broader test generation
  would need separate designs.

## Known caveats

- Local execution is not a sandbox and does not promise judge-equivalent
  timing. Processes that escape both process-group and any cgroup
  containment may survive; cleanup confirmation is an observation, not proof.
- macOS memory enforcement samples group physical footprints at a 10 ms
  target interval. It can miss spikes and has no overshoot bound; the
  displayed primary peak covers the root only. CPU-time limits remain
  unavailable on macOS (`not_validated`); pids limits are Linux-only.
- Transcript playback is a diagnostic heuristic: matching bytes and
  termination do not establish acceptance or reproduce interactor causality.
  Preserved playback verifies OS/architecture from the selected solution
  run's spec, including for retained Python/Java programs. Jobs predating
  OS/architecture recording still refuse portable programs; matching native
  executable headers remain eligible.
- Build-cache keys do not cover all external headers, libraries, compiler
  backends or host state. Bypass/clear the cache or change its salt after
  those change.
- The relay target of 35 µs or less per round trip in release mode has not
  been verified on a quiet machine.
- Minimum platform versions are declared but not verified.
- Site layouts can change. Real-page parser tests run in CI from a private
  encrypted fixture bundle ([sites contract §9.3](docs/contracts/sites.md#93-private-bundle)).
  The weekly [live site check](.github/workflows/live-smoke.yml) is advisory.
- Registry and main-workspace selection, workspace moves and link-based
  views are sketches with open questions in the
  [managed-workspace design](docs/design-workspace.md). Retained originals
  are dropped; revision pairs plus durable fetch history are permanent.

Evidence for the supervisor on each platform is in the
[runtime decision record](docs/decisions/runtime.md).

Workspace layout migration is complete: existing workspaces remain flat until
explicitly migrated; init reruns preserve their layout. Cross-layout
archive/restore and interrupted-migration recovery keep durable key semantics.
