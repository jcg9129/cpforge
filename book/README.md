# Building and updating the guide

The book uses **mdBook 0.4.52**, released 2025-07-14. The exact Linux archive
and its SHA-256 are pinned in `.github/workflows/docs.yml`. Python needs 3.11+
(`tomllib`) and the versions in `scripts/docs-requirements.txt`.

```sh
python3 -m venv .venv-docs
.venv-docs/bin/pip install -r scripts/docs-requirements.txt
cargo build --release --locked --bin cpf --features http-test-hooks
.venv-docs/bin/python -B -m unittest discover -s scripts -p 'test_docs*.py'
.venv-docs/bin/python -B scripts/docs_images.py --cpf target/release/cpf
python3 -B scripts/docs_sites.py
mdbook build book
python3 -B scripts/docs_links.py book/book
```

Run with `--check` to regenerate into a temporary directory and compare bytes
with committed SVGs. Add `--check-determinism` to generate all selected captures
in two separate temporary output directories first. CI runs both checks in that
order, reusing the first generation for the committed-image comparison. A byte
mismatch reports capture ids and up to 40 lines of screen text diff (or a
style/geometry notice when text matches), and skips the committed-image check.
Capture failures also fail the run; neither pass accepts missing images.
`--only quick-wrong ui-problem` selects capture ids.
Regeneration does not read your HOME or configuration. Demo files use a short
anonymous directory under `/tmp`; check output uses a temporary directory
under the repo. Set `CPF_DOCS_TEMP_DIR` to the checkout to keep demo files there
as well. Rendered paths still use `/tmp/cpf-demo`. Demo directories are removed
after each capture; check output is removed after the run, including failures.
No browser, external font, image library or network access is needed by the generator.

`book/captures.toml` declares the id, terminal size, cwd, setup recipe, command,
expected exit or ordered key/wait steps. The Python recipes create each fresh
workspace with real `init`, `add`, `switch`, `fetch` and `test register` calls.
All example programs are C++ using the built-in `cpp` language. Their sources
and role configuration snippets live in `scripts/docs_examples.py`, and offline
tests check them against the chapters. `test_docs_examples.py` compiles them
with `g++`, verifies samples and the deterministic stress counterexample, and
exercises the checker, validator and guess-the-number protocol. It never runs
cpf or makes HTTP requests.
Every UI capture enters through the real `cpf ui`, `cpf switch` or `cpf contests` picker; no UI model is fabricated.
The `contests-picker` and `contests-tasks` recipes replay a synthetic AtCoder
current list followed, for the task screen, by the existing ABC086 contest page.
They use the real interactive command and wait for rows/task selections.
The two SVGs have not been generated in W4e because local Rust compilation is
excluded; their chapter references remain comments until rendered from the
updated binary. After building in the docs workflow, generate them with
`python3 -B scripts/docs_images.py --cpf target/release/cpf --only contests-picker contests-tasks`
and enable the chapter image references. No screenshot is fabricated.

The selection recipe uses fixed existing problem records. The picker capture
types `weird` and waits for the filtered CSES row; it starts no jobs.
The `active-link` capture adds local `sum` and `other` problems with C++ sources
and enables `[workspace] active = "active"`. It switches to each in turn and
filters `cpf doctor` to its `active link:` line.
It starts no jobs and needs no timestamps or measurement substitutions.
Each key step waits for visible text, then a quiet screen, with a timeout.
Recipes mirror the quick start's user `default_language = "cpp"` setting;
local examples also use `add --language cpp`. Recipes preserve the workspace
config created by `init`; stress recipes append a C++ generator run profile
with `{size}`. This uses C46's size-guided configuration fix. The Live capture
snapshots a slow C++ solution during execution. The `ui-work-tabs` recipe replays
the existing ABC086/A and CSES fixtures, adds two problem tabs and a contest tab
through `cpf tabs`, then starts a real stress search. Its generator completes
seed 5 and pauses the next iteration for 30 seconds (within a 60-second role
deadline), leaving the observed `stress 1` count stable while the UI switches
to the passed problem and then the contest. Teardown confirms quitting so the
background job is cancelled through the UI. Its chapter image reference stays
commented until rendered from a runnable W5-capable binary; `cargo check` and
`cargo test --lib` do not produce that binary. Generate and verify it through
the capture machinery, then enable the reference:

```sh
CPF_DOCS_TEMP_DIR="$PWD" .venv-docs/bin/python -B scripts/docs_images.py --cpf target/release/cpf --only ui-work-tabs
CPF_DOCS_TEMP_DIR="$PWD" .venv-docs/bin/python -B scripts/docs_images.py --cpf target/release/cpf --only ui-work-tabs --check-determinism --check
```

Fetch captures use the `http-test-hooks` build and `CPF_HTTP_REPLAY`.
The replay files come from these public synthetic `case.toml` files and their
response bodies under `book/fixtures/`:

- `cses`: CSES 1068, Weird Algorithm, for the quick start and problem fetch.
- `abc086` followed by `product`: the ABC086 contest task list and selected A.
- `product`: ABC086 A, Product, for every stress recipe.

These pages were written by us using existing parser fixtures as structural
examples. Their public titles, limits and samples were verified against the
live pages on 2026-12-22 in a prior user-approved fetch. No site HTML or
statement prose is copied. The contest lists A Product, B 1 21, C Traveling
and D Checker, all 2 sec / 256 MiB. We select only A because no existing fixture
establishes B's sample. Builds and tests never contact these sites.

The replay environment is invisible; commands and image titles contain the
plain CLI command. Each fetch invocation consumes exactly those exchanges.
Other captures get an empty replay that refuses accidental HTTP requests.
Only `fetch-from-html` copies the synthetic Weird Algorithm page to `saved.html`
and uses `--from-html`. No private bundle or real-site page is read. The CI
build includes the default `ui` feature and `http-test-hooks`.

Stress captures show samples passing, configuration, the failing search,
shrunk input/expected/actual, promotion, the corrected catalog run, and a clean
20-iteration search with `--no-iteration-progress` so timing cannot add
iteration notices. The generator reads size and seed, using `std::mt19937`'s
raw values modulo size. Seed 5 gives `4 7` at size 8 and `2 1` at size 2.
Capture commands/cwds containing `FAILURE` resolve to the real original id
created by setup; the title uses the same fixed failure epoch as screen text.
cpf promotion resolves the committed shrunk child.
Interactive captures use a local `guess` problem with fixed hidden numbers
50 and 100: the off-by-one solution passes the former and fails the latter.
The second part replaces the fixed interactor with an adaptive C++ interactor,
showing its configuration, binary search passing in exactly seven guesses,
the buggy solution failing, and the adaptive failure transcript in `cpf ui`.
The adaptive interactor always keeps the upper part when the remaining parts
have equal size, so these captures are deterministic without a seed.
The configuration-only capture starts no session. All custom checkers and
interactors write APPES reports without a header.

## Capture sizes

Command-output captures use 100 columns, except `quick-wrong` and `organise`,
which use 110 so the WA diagnostic and the fixed listing timestamps fit
without wrapping mid-word. Command-output captures may
use up to 110 columns when needed for that reason; record each exception here.
Their declared line count is a PTY capacity; the renderer trims empty bottom
rows to a fixed minimum of three lines. Visible styled spaces are retained.
UI captures keep their full 32 rows and use 100 columns, the threshold for
side-by-side panes. They use `cpf ui` with default Unicode borders.

The environment is constructed from an allowlist. TERM is xterm-256color,
COLORTERM truecolor, TZ UTC, locale C.UTF-8, and HOME/XDG/TMPDIR point inside
that capture's temporary directory. NO_COLOR is absent. PATH contains only
the temporary cpf link and system tool directories. The capture does not
inherit editor, proxy, hook or user-config variables.

For command-output captures, the exact temporary-directory prefix is replaced
with `/tmp/cpf-demo` before pyte emulation, so paths wrap identically even when
`CPF_DOCS_TEMP_DIR` is long. UI frames keep their original geometry and replace
paths after emulation. All other substitutions operate on emulated cells.
The renderer emulates bytes with pyte, then draws SVG cells with a generic
monospace font stack. Every glyph is drawn at its terminal column with
`textLength` and `lengthAdjust="spacingAndGlyphs"`: one cell is exactly 9 SVG
units, and a wide glyph spans 18. This keeps box-drawing and block characters
at their cell widths even when a fallback font has different metrics. It
preserves ANSI 16/256/truecolour, bold, underline, inverse and italic styles.
It escapes XML text. There are no linked assets.

## Substitution allowlist

`scripts/docs_images.py` defines the complete allowlist in `SUBSTITUTIONS`,
`METRICS`, and the contextual path/job mappings. Each rule uses a fixed,
plausible example value, including its printed unit:

| Field/context | Fixed example / rule |
|---|---|
| This capture's temporary directory prefix | `/tmp/cpf-demo`; keep the remaining path. Other paths are untouched. |
| Full job ids | `20261222120000000-6b1a9c3e4d8fa2c1`, then vary the hexadecimal suffix by job creation order (both the clipped history prefix and six-digit suffix stay distinct). Keep the valid full id shape. |
| Clipped job id in a history row before its local date | The corresponding prefix of the full fixed job id, retaining its printed width. |
| `job` heading suffix, comparison suffixes, and history detail after `N tests` | The corresponding six hex digits, e.g. `8fa2c1 -> 8fa2c2`; unrelated hex strings are untouched. |
| Stress failure epoch, including resolved command titles and a list id clipped after its sequence | `7a3c9e21b8644f0da6e5128c93bf7402`; keep `f-`, sequence, iteration and `-s` suffix. |
| ISO timestamps, including timestamps split across PTY rows | `2026-12-22T12:00:00Z`; include trailing padding so tab-aligned columns retain their widths even when fractional precision changes. |
| UI local dates | `12-22 12:00:00`. |
| `last run` relative age | `2 min ago`, covering `just now` and minute/hour/day ages. |
| Detail `time … /` measurement | `12 ms`; keep the limit after `/`. |
| Detail `memory` measurement | `14.0 MiB`; keep the memory limit. |
| Transcript `gap` | `1 ms`. |
| Transcript `+…` offset | `1 ms`, right-aligned in the eleven-column duration field; keep `+`. |
| Transcript `N chunks` duration | `12 ms`; keep chunk count. |
| Interactive session header after `S … \| I … \|` | `12 ms`; keep both exit statuses. |
| Test-list time after verdict chip | `12 ms`, right-aligned in the tool's seven-column field. |
| History time after passed/total | `12 ms`. |
| Live heading elapsed time | `125 ms`; recompute the empty gauge's width so the label ends at the same column. |
| Live running-row elapsed time | `125 ms`; keep the test id and limit. |
| Live spinner | Fixed first frame: `⠋` (Unicode) or `\|` (ASCII). |
| Eight-cell time bars after measured durations | `▰▱▱▱▱▱▱▱` (Unicode) or `#-------` (ASCII), matching the fixed short measurement. |
| CLI test elapsed time after verdict | `12 ms`; keep test id, verdict and diagnostic. |
| CLI measured test memory | `3.1 MiB`; keep limits and diagnostic values. |
| Clean stress elapsed time | `3.20 s`; keep iteration count and seed range. |
| Doctor `build cache size` | `32768 bytes` for the C++ demo; keep cache entries and the configured byte cap. |

The aligned seven-column test time and eleven-column transcript duration fields
retain their original width. Pane borders stay in their original columns;
shorter inline values and paths leave padding before the border, and longer
values are clipped to the pane width. The empty Live gauge adjusts to its
fixed elapsed label. Measurements with variable-width inline formatting use
the fixed example's width rather than preserving volatile digit counts.

Command text, verdicts, tests, seed values, answers and source text are not
rewritten. Resolved failure epochs in command titles use the listed substitution. Resource limits are not measurements. A change to this list needs
an offline regression test. Inspect every regenerated SVG before committing.
Do not add a general rule that hides diagnostics or unknown numeric fields.

The site table is generated from `src/names.rs` and metadata in public
synthetic parser cases, preferring the guide replay cases for CSES and AtCoder.
`docs_sites.py --check` detects registry drift.
The offline HTML checker verifies internal files and fragment ids, including
images and site-base links. It never checks external URLs.

## First branch run

Rust builds and real cpf execution are forbidden in the C44 editing workspace.
The editing revision therefore contains the manifest, recipes and chapters
without fabricated SVGs. Offline tests may compile the C++ examples with `g++`;
all their temporary files stay inside the worktree. The image check intentionally
fails until reviewed SVGs are present. The workflow sets
`CPF_DOCS_ARTIFACT_DIR` and uploads every successfully generated SVG as the
`docs-images` artifact even on failure. Download it, inspect it, copy its SVGs
to `book/src/images/generated/`, and commit them in the branch. Fix any capture
failure reported in the log before retrying. Once images are committed, CI
checks their bytes on every run. The source chapters also display those SVGs
on GitHub. Do not replace this with a check that silently accepts missing files.

In repository Settings → Pages, choose **GitHub Actions** as the source.
Main pushes deploy to https://jcg9129.github.io/cpforge/ after all checks pass.
Pull requests, g2 branches and manual dispatches build and check only. Fork
pull requests need no write permissions. No change to the main CI lanes is
required.

C45 adds `site-codeforces`, `site-atcoder` and `site-debug`. Their `sites`
recipe creates real placeholders with offline fetch and explicit
`--create-on-failure`, then inspects the user site settings without running
a compiler. The `sed` filter retains the matched site, effective
build argv and each argument's origin. Generate and review these SVGs in CI
under the same no-local-cpf constraint as the first branch run above.

The switch picker has PTY regression checks using this same harness. With an
existing UI-enabled executable, run `python3 scripts/test_switch_picker.py --cpf
<path-to-cpf>` to check filtering, Enter selection and Esc/q cancellation, including
the saved selection and active link.

C50 adds `submit-local` and `submit-inline`. The `submit` recipe writes a tiny
header outside the demo workspace and a Python stand-in that replaces its one
include. It configures the generic submit table with `profile = "judge"`, whose
build command has no personal include path. No real distill or personal library
is needed. `submit-inline` shows the plain `cpf submit-prep` output.
Generate and review these SVGs in CI under the no-local-Rust-build constraint
above; they are not fabricated in the editing worktree.
