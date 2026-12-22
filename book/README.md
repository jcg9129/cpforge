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
with committed SVGs. `--only quick-wrong ui-problem` selects capture ids.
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

All command-output captures use 100 columns. Their declared line count is a
PTY capacity; the renderer trims empty bottom rows to a fixed minimum of
three lines. Visible styled spaces are retained. UI captures keep their full
32 rows and use 100 columns, the threshold for side-by-side panes. No current
screen needs 120 columns; document a specific screen and reason here before
adding an exception.

The environment is constructed from an allowlist. TERM is xterm-256color,
COLORTERM truecolor, TZ UTC, locale C.UTF-8, and HOME/XDG/TMPDIR point inside
that capture's temporary directory. NO_COLOR is absent. PATH contains only
the temporary cpf link and system tool directories. The capture does not
inherit editor, proxy, hook or user-config variables.

The renderer emulates bytes with pyte, then draws SVG cells with a generic
monospace font stack. It preserves ANSI 16/256/truecolour, bold, underline,
inverse and italic styles. It escapes XML text. There are no linked assets.

## Substitution allowlist

`scripts/docs_images.py:SUBSTITUTIONS` is the complete list. Captures replace:

- This capture's temporary directory prefix with `/demo`.
- Full job ids and contextual six-character UI job suffixes with fixed ids, numbered by job order.
- The 32-digit random epoch in stress failure ids with zeroes; keep the
  sequence, iteration and shrunk suffix.
- ISO and UI local timestamps with a fixed date/time.
- Measured duration and memory fields in declared UI display contexts with
  `TIME` and `MEM`. Live spinner position is `*`; the empty Live progress
  gauge has a fixed width after its elapsed label is substituted.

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
