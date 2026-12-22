# Use the terminal interface

Inspect a problem and its results without leaving the terminal. Use a
workspace with the local `sum` example and a completed test run:

```sh
cpf ui --ascii
```

![Workspace screen](images/generated/ui-workspace.svg)

The Workspace screen lists problems, status, tags and the last verdict.
These images use `--ascii` for plain borders; `cpf ui` also supports Unicode.
Use a terminal at least 80 columns wide. At 100 columns, panes sit side by
side. Click a row or use `j`/`k` and the arrow keys. `/` filters names and tags.
`e` opens your editor. `r` refreshes. `W` toggles watch; `A` chooses whether a
change cancels a running watch job. `q` quits; `?` shows the current keys.

## Inspect a test

Press Enter on a problem:

![Problem screen](images/generated/ui-problem.svg)

The Problem screen shows test verdicts and details. Tab changes pane focus.
`[` and `]` choose Diff, Input, Stderr and Checker tabs. `h`/`l` scroll
horizontally; `0` resets that scroll. `d` changes diff mode; `w` shows
whitespace. The source file can differ from the last run; `*` marks changes.

Press `t` to test all enabled cases, Enter to run the selected case, or `T`
to run failed cases. While a deliberately slow sum solution runs, you see:

![Live test screen](images/generated/ui-live.svg)

The Live screen shows queued and running work. Ctrl-C or `x` cancels;
repeat to kill. After completion you return to Problem. `R` reruns eligible
failed interactive sessions. `s` prepares a source copy. `u` prepares and
tests a stage submission when you configure stage mode. Esc returns.

## Compare runs

Press `H` from Workspace or Problem:

![History screen](images/generated/ui-history.svg)

History lists retained jobs. Enter opens a historical result; it stays read
only. `c` marks a job and `C` compares marked jobs or the previous job:

![Comparison screen](images/generated/ui-comparison.svg)

The comparison groups changed, fixed and still-failing results. Enter opens
the selected test's historical diff. Esc returns to History. Pruned captures
show `not retained` rather than current file contents.

## Run a command or fill a form

Press `:` or Ctrl-P:

![Command palette](images/generated/ui-palette.svg)

Type a CLI command without the `cpf` prefix. Tab completes from clap.
Up/Down selects a completion; Ctrl-Up/Down recalls history. The palette
parses quotes and arguments; it does not run a shell. Enter runs or reviews
the command. For example, `status` opens a captured result:

![Command result screen](images/generated/ui-result.svg)

Use PageUp/PageDown to scroll output; Esc returns. Type `test` in the palette
and press Ctrl-F to open its form:

![Guided test form](images/generated/ui-form.svg)

Tab or Up/Down moves fields. Space toggles flags; Left/Right selects choices.
Enter reviews the final argv; a second Enter runs it. Forms validate values
with the same parser as the CLI. Esc leaves review or closes the form.

On Workspace, `F` opens the fetch form:

![Fetch form](images/generated/ui-fetch.svg)

Enter a problem or contest URL and choose the selection flags you need.
For saved HTML, use the CLI's `--from-html` path from [fetching](fetching.md).
The form does not add a saved-page field.

On Workspace, `a` opens the archive form:

![Archive form](images/generated/ui-archive.svg)

Review the plan before applying it. Destructive commands show their planned
work and require the exact confirmation text shown. `D` opens inspection:

![Doctor and configuration screen](images/generated/ui-doctor.svg)

This screen combines capabilities, toolchains, limits and effective config.
Read it when a command refuses a local limit or cannot find a tool.

## Inspect stress and interactive failures

On Problem, press `S` after the stress example:

![Stress failures screen](images/generated/ui-stress.svg)

Enter replays the selected failure; `b` uses retained programs. `o` opens
saved or minimised input. `p` asks to promote a failure to a test. Press `n`
to set up another search:

![Stress search form](images/generated/ui-stress-form.svg)

Choose a seed and budgets, then Enter starts the search. Ctrl-C cancels it.
For a failed interactive test, press `I` on Problem instead:

![Transcript timeline](images/generated/ui-transcript.svg)

The timeline shows both directions of the dialogue. `f` filters direction,
`g`/`G` jumps to the ends and `n`/`N` moves between gaps or markers.
`P` plays back the current solution, `B` preserved programs, and `E` eagerly.
`D` jumps to a reported divergence. PageUp/PageDown scrolls the selected
chunk. Persistent sessions have per-case transcripts and limit playback as
[described earlier](interactive.md).

Press `?` on any screen for its key map:

![Contextual help overlay](images/generated/ui-help.svg)

Esc closes help. The
[terminal interface reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#terminal-interface)
contains every key and form rule. Next, [organise the workspace](organising.md).
