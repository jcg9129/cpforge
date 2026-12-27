# Use the terminal interface

Inspect the local `sum` problem and a completed test run in the terminal:

```sh
cpf ui
```

![Workspace screen](images/generated/ui-workspace.svg)

The Workspace screen lists problems and their latest results. `--ascii`
selects plain borders; the captures use the default Unicode borders. Use at
least 80 columns; panes sit side by side at 100 columns.

| Key | Action |
|---|---|
| `j` / `k`, Up / Down | Move between rows; clicking also selects a row. |
| `/` | Filter names and tags. |
| `e` | Open the editor. |
| `r` | Refresh. |
| `W` | Toggle watch. |
| `A` | Choose whether a change cancels a running watch job. |
| `?` | Show keys for the current screen. |
| `q` | Quit. |

## Choose your keys

Use `cpf config paths` to locate your user config, then add:

```toml
[ui.keys]
leader = "ctrl-a"

[ui.keys.global]
"leader f" = "filter"
"g g" = "first"

[ui.keys.workspace]
"ctrl-t" = "run_tests"
"W" = "none"
"ctrl-r" = { mode = "review" }

[ui.keys.mode.review]
"j" = "move_down"
"k" = "move_up"
```

Run `cpf config check` or `cpf config show ui.keys` to validate and inspect
the bindings with their origins. Open `?` in the UI to see your effective keys.
Type Ctrl-A then `f` to filter; the footer shows `leader …` while it waits.
A sequence times out after one second. Ctrl-R enters review mode; Esc leaves it.
Text fields still receive normal text, Backspace, Enter and Esc first.

Bindings belong in your user file, including an explicit `--config` replacement.
A workspace `cpforge.toml` cannot set `ui`. A command binding such as
`"ctrl-x" = { command = "my-check" }` runs your resolved `[commands.my-check]`
entry for the selected problem through the command palette. See the
[full action reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#configurable-ui-keys) for action
parameters, convenience names and platform overlays.

## Inspect a test

Press Enter on a problem:

![Problem screen](images/generated/ui-problem.svg)

The Problem screen pairs verdicts with test details. `*` marks source changes
since the last run.

| Key | Action |
|---|---|
| Tab | Change pane focus. |
| `[` / `]` | Choose Diff, Input, Stderr or Checker tabs. |
| `h` / `l` | Scroll horizontally. |
| `0` | Reset horizontal scroll. |
| `d` | Change diff mode. |
| `w` | Show whitespace. |
| `t` | Test all enabled cases. |
| Enter | Run the selected case. |
| `T` | Run failed cases. |
| `R` | Rerun eligible failed interactive sessions. |
| `s` | Prepare a source copy. |
| `u` | Prepare and test a stage submission, when configured. |
| Esc | Return to Workspace. |

Press `t` to start a test run:

![Live test screen](images/generated/ui-live.svg)

Live shows queued and running work. This capture uses a slow sum solution.
After completion, cpf returns to Problem. Ctrl-C or `x` cancels the run;
repeat to kill it.

## Compare runs

Press `H` from Workspace or Problem:

![History screen](images/generated/ui-history.svg)

History lists retained jobs. Mark a job with `c`, then compare with `C`:

![Comparison screen](images/generated/ui-comparison.svg)

The comparison groups changed, fixed and still-failing results. Pruned
captures show `not retained`.

| Key | Action |
|---|---|
| Enter in History | Open a historical result, which is read only. |
| `c` in History | Mark a job. |
| `C` in History | Compare marked jobs or compare with the previous job. |
| Enter in Comparison | Open the selected test's historical diff. |
| Esc | Return to the previous screen. |

## Run a command or fill a form

Press `:` or Ctrl-P to enter a CLI command without the `cpf` prefix:

![Command palette](images/generated/ui-palette.svg)

The palette parses quotes and arguments. It does not run a shell.

| Key | Action |
|---|---|
| Tab | Complete from clap's command definitions. |
| Up / Down | Select a completion. |
| Ctrl-Up / Ctrl-Down | Recall command history. |
| Enter | Run or review the command. |
| Ctrl-F | Open a guided form for the command. |

Type `status` and press Enter:

![Command result screen](images/generated/ui-result.svg)

The result retains command output. PageUp / PageDown scrolls it; Esc returns.

Type `test` in the palette and press Ctrl-F:

![Guided test form](images/generated/ui-form.svg)

Forms use the same value parser as the CLI.

| Key | Action |
|---|---|
| Tab, Up / Down | Move between fields. |
| Space | Toggle a flag. |
| Left / Right | Select a choice. |
| Enter | Review the final arguments; press again to run. |
| Esc | Leave review or close the form. |

On Workspace, press `F`:

![Fetch form](images/generated/ui-fetch.svg)

Enter a problem or contest URL and choose selection flags. For saved HTML,
use the [CLI's `--from-html` option](fetching.md#sites-that-block-automated-requests).
The form has no saved-page field.

On Workspace, press `a`:

![Archive form](images/generated/ui-archive.svg)

Review the plan before applying it. Destructive commands require the exact
confirmation text shown.

Press `D` to inspect the host and configuration:

![Doctor and configuration screen](images/generated/ui-doctor.svg)

Use this screen when a command refuses a local limit or cannot find a tool.

## Inspect stress and interactive failures

On Problem, press `S` after the stress example:

![Stress failures screen](images/generated/ui-stress.svg)

The saved failures can be replayed or promoted to catalog tests.

| Key | Action |
|---|---|
| Enter | Replay the selected failure. |
| `b` | Replay with retained programs. |
| `o` | Open saved or minimised input. |
| `p` | Prepare promotion to a test. |
| `n` | Open a new stress search form. |

Press `n` to configure another search:

![Stress search form](images/generated/ui-stress-form.svg)

Choose a seed and budgets, then press Enter to start. Ctrl-C cancels.

For a failed interactive test, press `I` on Problem:

![Transcript timeline](images/generated/ui-transcript.svg)

The timeline retains both directions of the dialogue. Persistent sessions
have per-case transcripts and the [playback limits described earlier](interactive.md).

| Key | Action |
|---|---|
| `f` | Filter direction. |
| `g` / `G` | Jump to the start or end. |
| `n` / `N` | Move between gaps or markers. |
| `P` | Play back the current solution. |
| `B` | Play back preserved programs. |
| `E` | Play back eagerly. |
| `D` | Jump to a reported divergence. |
| PageUp / PageDown | Scroll the selected chunk. |

Press `?` on any screen:

![Contextual help overlay](images/generated/ui-help.svg)

Esc closes help. The
[terminal reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#terminal-interface)
contains every key and form rule. Next, [organise the workspace](organising.md).
