# Development

Requires Rust 1.88 or later (edition 2024) and the platform's native linker.
From the repository root:

```sh
cargo build --workspace --locked
cargo test --workspace --all-targets --locked
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
```

The CLI binary is `target/debug/cpf`. Building/testing the whole workspace
also builds the test fixture binary; see its [harness documentation](../crates/cpf-fixture/README.md)
for individual test invocations. CI provisions C++, Python 3.12 and JDK 21
for workflow validation.

The separate [live smoke workflow](../.github/workflows/live-smoke.yml) runs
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

The [script](../scripts/live_smoke.py) names the fixed problems in `PROBLEMS`.
Its `run --cpf <release-binary>` command contacts the real sites; public
parser tests use synthetic fixtures and replay transport instead (sites
contract §9.1). CI also runs real-page parser tests from a private encrypted
fixture bundle ([sites contract §9.3](contracts/sites.md#93-private-bundle)),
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
