# Roadmap

cpforge is in early development. This file separates what is implemented from
what is planned. The design documents and contracts also describe behavior
that is not yet available. No milestone here promises a release date.

## Implemented: CLI foundation

Validated in CI on Linux and macOS:

- The process supervisor: spawn, observe and reap ownership, cancellation,
  deadlines, bounded output capture, a cleanup service and typed
  measurements.
- Connected runs for interactive problems. These are the process and relay
  mechanics only; interactive judging is not implemented yet.
- The job engine, with reports and the `--json` and `--events` outputs.
- The workspace commands: `init`, `add`, `current`, `switch`,
  `test add/register/ls/enable/disable`, `build`, `test`, `run`, `cmd`, `config`,
  `doctor`, `status`, `clean`, `adopt`, `ignore`, `gitignore` and `fsck`.

Also implemented:

- Judging with simple and testlib checkers and validators, answer files and
  scored problems.
- File-based input and output for batch problems.
- Seeded stress testing of batch problems with `cpf stress`, saved failures,
  `cpf stress ls`, replay with current sources or preserved programs, and
  promotion with `cpf test add --from-stress`.
- Remote problem identities, tags, workflow status, notes, `cpf ls` with
  filters, `cpf ls --archived`, and `cpf search` across a workspace and
  archive roots, including `--root`.
- Fetching from AtCoder (problems and contests) and the CSES problemset
  (tasks and sections), with offline HTTP caching, JSON output, history and
  status. Per-host request spacing and cooldowns are shared across `cpf`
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

- On Windows, `build`, `test`, `run`, `cmd`, `stress` and `submit-prep`
  stage mode refuse with exit status 10 until a Windows supervisor exists.
  `stress ls`, saved-failure promotion and source-copy submission work.
- Interactive judging is on hold. Interactive problems refuse before job
  admission with exit status 7.
- `cpf interactor-test` refuses with "not available yet" (exit status 2).

## Next

- Interactive problems with adaptive interactors, and `cpf interactor-test`.

Not planned for the first release, and refused when requested: parallel test
execution, a build cache, cgroup accounting, subtasks, output-only and
multi-case problems, stress shrinking, byte-stream replay of interactive
sessions, per-test checker overrides, retained download originals, and
CSES contests.

No release date is set. Whether to publish a pre-release is decided once
the items above are done.

## After that

- A terminal UI over the same job API.
- More site adapters as parser fixtures allow: Timus, Szkopuł, UOJ, QOJ,
  DMOJ, Library Checker, Codeforces and Project Euler.

## Later

Windows supervisor, cgroup accounting, parallel test execution, a build
cache and editor integration. Hardened isolation, automatic submission and broader
test generation would need separate designs.

## Known caveats

- Local execution is not a sandbox and does not promise judge-equivalent
  timing. Processes that leave their process group are outside containment,
  and cleanup confirmation is an observation, not proof.
- The relay target of 35 µs or less per round trip in release mode has not
  been verified on a quiet machine.
- Minimum platform versions are declared but not verified.
- Site layouts can change. Real-page parser tests run in CI from a private
  encrypted fixture bundle ([sites contract §9.3](docs/contracts/sites.md#93-private-bundle)).
  The weekly [live site check](.github/workflows/live-smoke.yml) is advisory.
- Registry and main-workspace selection, workspace moves, link-based views
  and retained download originals are sketches with open questions in the
  [managed-workspace design](docs/design-workspace.md).

Evidence for the supervisor on each platform is in the
[runtime decision record](docs/decisions/runtime.md).
