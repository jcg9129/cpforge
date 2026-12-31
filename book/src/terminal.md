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
| `v` | Open the page in a browser. |
| `e` | Open the editor. |
| `r` | Refresh. |
| `W` | Toggle watch. |
| `A` | Choose whether a change cancels a running watch job. |
| `?` | Show keys for the current screen. |
| `q` | Quit. |

Press `v` (web) to open the selected problem or contest page, or the submission
result URL. The existing `w` key toggles whitespace, so web uses `v`. URLs are
also hyperlinks; holding Option in iTerm2 or Fn in Terminal.app lets the
terminal handle clicks while the UI captures the mouse. Set `hyperlinks = false`
in `[ui]` to disable hyperlinks; ASCII mode and `TERM=dumb` disable them too.

## Colors

Normal text follows your terminal's foreground. Choose `dark` (default),
`light` or `mono` in your user config, and replace individual role styles:

```toml
[ui.theme]
preset = "light"

[ui.theme.styles]
accent = "blue bold"
selection = "bg:#dce6f0"
```

Styles accept a foreground color, `bg:<color>` and modifiers such as `bold`
or `underline`; `none` clears a role's style. Overrides replace the whole
style. RGB overrides apply as written on any terminal. `NO_COLOR` or
`--color never` forces mono and ignores overrides; ASCII mode is independent.
Use `cpf config show ui.theme` (also `--json`) to inspect effective styles
and their origins. See the [complete grammar, roles and preset values](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#colors-and-styles).

![Light palette on the problems screen](images/generated/ui-light.svg)

## Work tabs

Keep up to nine problems or contests open while you work. Each tab remembers
its screen, selection, filter, scroll and detail pane, and can own one job.
For example, leave a stress search running while you inspect a passed test
in another tab.

![Three work tabs: a problem, a passed problem and a contest with its solved count](images/generated/ui-work-tabs.svg)

The bar shows running progress and completed results. Contest tabs show
solved members out of total members (`3/7 ✓`), using the workspace workflow
status, plus the member and job status while a job runs in that tab. Enter
opens a member inside the contest tab; Esc returns to its member list with
the selection and filter preserved.

| Key | Action |
|---|---|
| Alt-Left / Alt-Right, `z T` / `z t` | Previous / next work tab. |
| Alt-1 … Alt-9 | Select a numbered tab. |
| Ctrl-N | Add the selected problem or workspace contest row as a tab. |
| Ctrl-W | Close the current tab. |
| Alt-Shift-Left / Alt-Shift-Right | Move the current tab left / right. |

These actions are rebindable as `tab_prev`, `tab_next`, `tab_go`, `tab_add`,
`tab_close` and `tab_move_left` / `tab_move_right`. Tab switches to problems
update the workspace active link and run `on_switch`, like `cpf switch`.

The same workspace tab record is available from the command line:

```sh
cpf tabs
cpf tabs add cses:1068
cpf tabs add --contest abc086
cpf tabs go 2
cpf tabs move 2 1
cpf tabs rm 1
cpf tabs clear
```

Use your saved contest's name in place of `abc086`; `cpf tabs --json` lists
machine-readable entries. Tabs persist between UI sessions, but jobs stop
with the UI. Closing a busy tab or quitting with jobs running asks for
confirmation, then cancels those jobs.

Set these options in your user configuration:

```toml
[ui]
bell = false

[ui.tabs]
max_running = 2
```

`ui.bell` defaults to false. Completed background jobs always post a one-line
notice; enabling it also rings the terminal bell. `ui.tabs.max_running`
defaults to 2 and accepts 1–9. Additional jobs wait in their tabs as `queued`;
each running job keeps its own `--jobs` setting.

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
