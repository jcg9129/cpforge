# Work with problems

Add a local sum problem when you already have a statement and test data.
Continue in your workspace:

```sh
cpf add sum --language cpp
cpf switch sum
cpf edit --path
cpf ls
```

![A local problem in the workspace list](images/generated/workspace.svg)

The image shows the local sum example in a fresh workspace. `add` creates
identity `local:sum`. It records C++ as the language. It creates a source
only when you configure a template. Write `main.cpp` yourself otherwise.
`edit --path` prints the absolute solution paths. Use `cpf edit` to open them in
`$VISUAL`, then `$EDITOR`, or the system default editor.

New workspaces use the `site` layout:

```text
cpforge.toml
problems/local/sum/problem.toml
problems/local/sum/main.cpp
problems/local/sum/tests.toml
problems/cses/1068/problem.toml
contests/
.cpforge/
```

`problem.toml` records identity and metadata under `[problem]`. Its `[config]`
table overrides solution settings, such as `language = "cpp"`.
`cpforge.toml` holds workspace settings and language profiles. Keep each
file's existing `schema = 1` and identity. Use `cpf config check` after edits.
The [configuration contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/config.md)
lists keys and how layers merge.

The older `flat` layout puts the same problems at `problems/sum/` and
`problems/cses-1068/`. Check with `cpf layout`. Review `cpf layout flat`, then
use `cpf layout flat --apply` to migrate. Use `site` to move back. Do not
move problem directories or edit `.cpforge/layout.toml` yourself.

Selection comes from `--problem`, your current problem directory, then the
saved `switch` selection. `cpf status` compares files with the last completed
run; `cpf status --all` covers the workspace. `cpf ls` lists metadata.

## Selecting problems

Fetch and select in one command: `cpf fetch <url> --switch`. To select a problem
already in this workspace, paste its URL:

```sh
cpf switch https://cses.fi/problemset/task/1068
```

![Select an existing problem by URL](images/generated/selection-url.svg)

A unique native id also works, without knowing the site prefix:

```sh
cpf switch abc086_a
```

![Select by a unique short name](images/generated/selection-short.svg)

If two sites use the same native id, cpf lists the identities and titles:

```text
1068 matches cses:1068 (Weird Algorithm), timus:1068 (Sum); use one of these identities
```

![An ambiguous short name lists the candidates](images/generated/selection-ambiguous.svg)

Use one of those identities to choose. A local problem named `1068` takes
precedence. Short names match whole ids, first exactly and then ignoring case.
All these references select existing problems; they never download anything.
A missing supported URL suggests `cpf fetch <url>`.

Run `cpf switch` alone in a terminal to open the picker. Type part of an identity,
title or tag, or a query such as `tag:dp -status:solved`, to filter; Up/Down moves, Enter selects, and Esc/q cancels without
changing the saved selection. The list starts with the most recent run or fetch.
The picker needs a build with the `ui` feature; scripts should pass a reference.

![The picker filtered by a typed title](images/generated/switch-picker.svg)

Other built-in languages include Python and Java; see the
[language rules](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/config.md#64-built-in-languages).
Use `default_language = "cpp"` from the quick start or pass `add --language cpp`.
For a template, merge this into
`cpforge.toml` and create `templates/main.cpp` beside it:

```toml
[languages.cpp]
template = { path = "templates/main.cpp" }
```

Then `add --language cpp` copies your template to the configured source
path. Named language profiles let you choose build variants with `--profile`.
See the [language and template rules](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/config.md#6-languages-and-targets).
Next, [fetch problems](fetching.md) or [register tests](testing.md).

## Edit in one place

To keep one editing path, add this to your workspace's `cpforge.toml`:

```toml
[workspace]
active = "active"
```

After `cpf switch sum`, `active/` is a link to sum's real problem directory.
Your editor can keep `active/main.cpp` open and follow each switch.
Files stay in the real problem directory. Here two local C++ problems,
`sum` and `other`, show the link following the selection:

![Switching problems updates the active link shown by cpf doctor](images/generated/active-link.svg)

`cd active && cpf test` tests the selected problem. A running
`cpf test --watch` keeps the problem it started with.

This setting belongs only in workspace config, not user or problem config.
Use a relative path inside the workspace, outside `.cpforge`, `problems`
and `contests`. There is one link for the single saved selection.
Two terminals share it. An existing real file or directory at that path
is left alone with a warning. Windows does not support active links yet;
cpf prints a note.

For several problems at once, use `active/` for the one you edit.
For work running in parallel, use the real directory from `cpf current --path`
or pass `--problem`, so a `cpf switch` elsewhere does not move it.

Review the ignore entry with `cpf gitignore`, or write it with
`cpf gitignore --write`. `cpf fsck --apply` repairs a broken link against
the saved selection. `cpf doctor` shows its state.

## Build like your judge

Put judge-specific flags in your **user configuration** (the same file where
you set `default_language`). These examples use `g++`; choose the compiler
and flags that your judge currently publishes:

```toml
[sites.codeforces.languages.cpp.build]
argv = ["g++", "-std=gnu++23", "-O2", "-DONLINE_JUDGE", "{sources}", "-o", "{artifact}"]

[sites.atcoder.languages.cpp.build]
argv = ["g++", "-std=gnu++20", "-O2", "-DATCODER", "{sources}", "-o", "{artifact}"]

[sites.codeforces.languages.cpp.profiles.debug.build]
argv = ["g++", "-std=gnu++23", "-g", "-DONLINE_JUDGE", "-D_GLIBCXX_ASSERTIONS", "{sources}", "-o", "{artifact}"]
```

cpf ships no judge presets because judges change compilers. Copy the judge's
published flags, including any required library include paths. These portable
examples demonstrate the configuration; check your judge's current settings.

A problem with identity `codeforces:1950-a` automatically uses the Codeforces
build, and `atcoder:abc086_a` uses AtCoder's. Local problems match `local`.
Fetching a placeholder keeps its identity and site. A contest resolves each
member's configuration independently. No per-problem table or site flag is needed.

Check which setting a problem gets. `config show --origin` prints every
effective value with the file and table it came from; `grep` keeps the two
lines that matter here:

```sh
cpf --problem codeforces:1950-a config show --origin | grep -E '^(matched_site|target\.build\.argv) '
cpf --problem atcoder:abc086_a config show --origin | grep -E '^(matched_site|target\.build\.argv) '
cpf --problem codeforces:1950-a config show --origin --profile debug | grep -E '^(matched_site|target\.build\.argv) '
```

![Codeforces build and its configuration origin](images/generated/site-codeforces.svg)

![AtCoder build and its configuration origin](images/generated/site-atcoder.svg)

![Codeforces debug profile and its configuration origin](images/generated/site-debug.svg)

Look for `matched_site = "codeforces"` (or `"atcoder"`) and the build's
`sites.codeforces.languages.cpp.build.argv` origin. With `--profile debug`,
the origin names `sites.codeforces.languages.cpp.profiles.debug.build.argv`.
A generic profile command replaces the site's base command; define a site
profile when that profile also needs judge flags.

Within the language row, user generic settings are followed by workspace
generic settings, user site settings, then workspace site settings. The
profile row uses the same order. A workspace site table can override your
user site table. Platform overlays work as usual within each contribution.
Only build/run stages and their profiles belong under site languages;
sources, templates and submission settings stay in the generic language table.
C++ checker and other role programs use the problem's site build too.
