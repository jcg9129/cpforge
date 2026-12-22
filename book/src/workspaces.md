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
`edit --path` prints the solution paths. Use `cpf edit` to open them in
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

To keep one editing path, set `[workspace] active = "active"` in
`cpforge.toml`. Then `switch` updates a relative link. Your editor can keep
`active/main.cpp` open while you switch problems.
A real file at `active` is preserved with a warning. Windows does not create
active links yet. `cpf current --path` gives the real path on every platform.

Selection comes from `--problem`, your current problem directory, then the
saved `switch` selection. `cpf status` compares files with the last completed
run; `cpf status --all` covers the workspace. `cpf ls` lists metadata.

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
