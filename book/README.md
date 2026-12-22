# Building and updating the guide

The book uses **mdBook 0.4.52**, released 2025-07-14. The exact Linux archive
and its SHA-256 are pinned in `.github/workflows/docs.yml`. Python needs 3.11+
(`tomllib`) and the versions in `scripts/docs-requirements.txt`.

```sh
python3 -m venv .venv-docs
.venv-docs/bin/pip install -r scripts/docs-requirements.txt
cargo build --release --locked --bin cpf --features http-test-hooks
.venv-docs/bin/python -B -m unittest discover -s scripts -p test_docs_images.py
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
under the repo. Demo directories are removed after each capture; check output
is removed after the run, including failures. No browser, external font, image
library or network access is needed by the generator.

`book/captures.toml` declares the id, terminal size, cwd, setup recipe, command,
expected exit or ordered key/wait steps. The Python recipes create each fresh
workspace with real `init`, `add`, `switch`, `fetch` and `test register` calls.
Sources are generated sum, checker, validator, interactor and stress examples.
Every UI capture enters through the real `cpf ui`; no UI model is fabricated.
Each key step waits for visible text, then a quiet screen, with a timeout.
The quick start uses the built-in C++ profile. Fetched problems have no
language selection by default, so its recipe mirrors the guide's small
`problem.toml` language edit. Local examples use `add --language python`.
Recipes preserve the workspace config created by `init`; stress recipes append
their generator profile. The Live capture snapshots a slow solution during execution.

Fetch captures use the `http-test-hooks` build and `CPF_HTTP_REPLAY`.
The replay files are generated from these public synthetic `case.toml` files
and their declared response bodies under `tests/fixtures/sites/`:

- `cses/ordinary`: the quick start and single-problem fetch.
- `cses/contest-list` followed by `cses/contest-task`: contest fetch with `--only A`.

The replay environment is invisible; commands and image titles contain the
plain CLI command. Each fetch invocation consumes exactly those exchanges.
Other captures get an empty replay that refuses accidental HTTP requests.
Only `fetch-from-html` copies the ordinary case's body to `saved.html` and
uses `--from-html`. No private bundle or real-site page is read. The CI build
includes the default `ui` feature.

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
| Stress failure epoch, including a list id clipped after its sequence | `7a3c9e21b8644f0da6e5128c93bf7402`; keep `f-`, sequence, iteration and `-s` suffix. |
| ISO timestamps, including timestamps split across PTY rows | `2026-12-22T12:00:00Z`; include trailing padding so tab-aligned columns retain their widths even when fractional precision changes. |
| UI local dates | `12-22 12:00:00`. |
| `last run` relative age | `2 min ago`, covering `just now` and minute/hour/day ages. |
| Detail `time … /` measurement | `12 ms`; keep the limit after `/`. |
| Detail `memory` measurement | `14.0 MiB`; keep the memory limit. |
| Transcript `gap` | `1 ms`. |
| Transcript `+…us` offset | `431` right-aligned in the original nine-column numeric field; keep `+` and `us`. |
| Transcript `N chunks` duration | `12 ms`; keep chunk count. |
| Interactive session header after `S … \| I … \|` | `12 ms`; keep both exit statuses. |
| Test-list time after verdict chip | `12 ms`, right-aligned in the tool's seven-column field. |
| History time after passed/total | `12 ms`, including compact `us`/`ms`/`s` input forms. |
| Live heading elapsed time | `125 ms`; recompute the empty gauge's width so the label ends at the same column. |
| Live running-row elapsed time | `125 ms`; keep the test id and limit. |
| Live spinner | Fixed first frame: `⠋` (Unicode) or `\|` (ASCII). |
| Eight-cell time bars after measured durations | `▰▱▱▱▱▱▱▱` (Unicode) or `#-------` (ASCII), matching the fixed short measurement. |
| Stress `iterations from seed … in …s` | `0.125s`; keep iteration count and seed. |
| Stress generator/brute/candidate `wall min/max/total` | `12000/12000/12000 us`; keep role and run count. |
| Stress failure summary retained `binaries bytes` | `768`; keep saved/promoted/not-saved counts. |
| Doctor `build cache size` | `0 bytes` for the fresh Python-only demo; keep cache entries and the configured byte cap. |

The aligned seven-column test time and nine-column transcript offset fields
retain their original width. Pane borders stay in their original columns;
shorter inline values and paths leave padding before the border, and longer
values are clipped to the pane width. The empty Live gauge adjusts to its
fixed elapsed label. Measurements with variable-width inline formatting use
the fixed example's width rather than preserving volatile digit counts.

Commands/titles, verdicts, tests, seed values, answers and source text are not
rewritten. Resource limits are not measurements. A change to this list needs
an offline regression test. Inspect every regenerated SVG before committing.
Do not add a general rule that hides diagnostics or unknown numeric fields.

The site table is generated from `src/names.rs` and metadata in public
synthetic `case.toml` files. `docs_sites.py --check` detects registry drift.
The offline HTML checker verifies internal files and fragment ids, including
images and site-base links. It never checks external URLs.

## First branch run

Rust builds and real cpf execution are forbidden in the C44 editing workspace.
The first revision therefore contains the manifest, recipes and chapters but
no fabricated SVGs. Its image check intentionally fails. The workflow sets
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
