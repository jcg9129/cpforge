# Use the terminal interface

`cpf ui` puts your workspace on one screen: the problems, their latest
results, a test's diff next to its input, live runs, stress failures and job
history. Everything it does runs the same `cpf` commands you would type, so
results and files are the same either way.

```sh
cpf ui            # open the workspace
cpf ui 1-c        # open with this problem shown
```

Use a terminal of at least 80×24. From 100 columns, lists and details sit
side by side. `--ascii` draws plain borders for terminals without Unicode
line drawing.

Start with **Actions**: press Space on a selected item, right-click its row,
or click **Actions** at the start of the footer. Shortcuts remain optional.
In query fields, forms and contest task lists, Space still edits text or toggles
a checkbox; use the footer button or right-click for the menu. The standalone
`cpf switch` picker also has Actions and runnable Help. Workspace-only actions
are dimmed there and in the standalone contest picker.

These shortcuts are also available:

| Key | Action |
|---|---|
| Space | Open the selected item’s action menu (outside forms and task lists). |
| `?` | Open runnable help for the current screen. |
| `:` or Ctrl-P | Type any `cpf` command (the command palette). |
| `q` | Quit. |

The mouse works too: click a row to select it, scroll the pane under the
pointer, click a tab, and drag the divider between list and details.

## A first session

This walks through solving one problem. It assumes a workspace with a fetched
problem and a solution template (see [Test your first solution](quick-start.md)).

**1. Find the problem.** The Workspace screen lists your problems, grouped
by workspace contest; problems in no contest are listed last under
**No contest**. Each row shows the latest verdict, your workflow status and
tags, and `*` when sources or tests changed since the last run. The preview
on the right shows limits, test count, the latest report and your notes.

![Workspace screen](images/generated/ui-workspace.svg)

Press Space to see actions for the highlighted problem or contest. The popup
names its target and keeps it even if the list refreshes. It groups actions
for this item, the screen/problem, then the workspace. Unavailable actions
stay dimmed with a reason; Enter on one repeats the reason in the note line.
Move with Up/Down or the mouse, then Enter or click to run. The displayed
shortcut also runs its entry. Type to filter with fuzzy matching; `/` starts
filtering explicitly when the first letter is also a shortcut. Esc closes
one layer. `?` opens the same runnable, grouped descriptions with your
effective keys.

After a sequence prefix such as `z`, a continuation popup appears after about
300 ms. It lists the effective keys and actions, including configured bindings.
It waits while visible: press a continuation or click a row to run it. Esc or
an unbound key closes it without running anything.

![Action menu for a problem](images/generated/ui-actions.svg)

Contest headers fold with `h` or Left, unfold with Right, and toggle when
clicked. Space opens their actions.

Move with `j` / `k` or the arrow keys. Press `/` to filter, for example
`dp -status:solved` (see [Filter the list](#filter-the-list)). Choose
**Fetch problems** from Actions to fetch a problem or contest from its URL,
and **Open page in browser** for
the selected problem (see [Open pages](#open-pages-in-the-browser)).

Choose **Actions → Go to problem…** to search every workspace problem by
id, title, contest or status, including problems outside the current filter
or contest tab. Enter or a row click opens its Problem screen for viewing.
The picker help states that this leaves the workspace selection unchanged.
To switch instead, click **s switch** in its footer, or press Tab to focus
the list and then `s`. Typing in the filter accepts `s` as ordinary text.

On a Problem screen, **Actions → Go to test…** finds a test by id, label or
verdict and jumps to it. On the Stress screen, **Actions → Go to stress
failure…** finds a saved failing iteration by seed or verdict. Moving in
these pickers only highlights rows; Enter or a click makes the jump.

**2. Open it and edit.** Press Enter to open the problem, then choose
**Actions → Edit solution** (or `e`) to edit in your editor (`$VISUAL`,
`$EDITOR` or the configured one).
The UI steps aside while the editor runs and comes back when you close it.

Opening a problem in the UI does not change the workspace selection or the
`active` link. Choose **Actions → Switch workspace selection** (or `s`) to
switch explicitly to the highlighted or viewed problem, or use `cpf switch`. The Workspace list marks the selection with `◆`
(`*` in ASCII). When viewing a different problem, the header names both:
`Viewing 2-a · Selection 1-c`. A matching selection has a compact marker; no
selection is shown as `Selection none`.

**3. Test.** Choose **Actions → Run tests…** to choose tests in a picker.
Every enabled test starts checked; click a row or press Space to toggle it,
then choose **Enter apply** to run the checked tests. The optional `t`
shortcut runs every enabled test directly.

For a deadline, parallel jobs or another profile, choose **Actions → Run tests
with options…**. Open **Tests** to select cases, set the deadline (for example
`500ms`), choose 1–4 jobs and a profile, then click **Run**. **Advanced** contains
Debug and No cache. The command alternative is
`cpf --problem local:p test --jobs=4 --deadline=500ms --profile=fast --no-cache --events`.

To add a case, choose **Actions → Add test…** (or `a` on Problem). Keep the
suggested free ID or choose another, enter multiline Input and Expected
output, and set Enabled. Enter in either text field inserts a newline;
whitespace and the final newline are preserved. Use each field's **Browse /
import** button to choose a file instead. Tab moves between controls;
**Add test** runs and **Cancel** closes without changes. A duplicate ID offers
**Pick a new ID** or **Replace existing ID**; replacement then requires the
usual Apply/Cancel review and keeps the previous data files.

![Add-test form](images/generated/ui-add-test.svg)

The equivalent command is
`cpf --problem local:p test add --id custom-2 --input-text='1 2' --answer-text='3'`.
For files, use `cpf --problem local:p test add --id custom-2 --input input.txt --answer answer.txt`.

![Live test screen](images/generated/ui-live.svg)

The Live screen shows each test as it is queued, runs and finishes. When the
run ends you are back on the Problem screen. To stop a run, press `x` or
Ctrl-C; press it again to kill the programs.

**4. Read a failure.** The Problem screen lists the tests with their verdicts
on the left and the selected test's details on the right.

![Problem screen](images/generated/ui-problem.svg)

The details have four tabs: **Diff** (expected answer and your output, with
the first difference brought into view), **Input**, **Stderr** (what your
program printed to stderr) and **Checker** (the judge's message). Switch tabs
with `[` and `]`, and the focused pane with Tab.

| Key | Action |
|---|---|
| `[` / `]` | Previous / next detail tab. |
| Tab | Move focus between the test list and the details. |
| `d` | Change the diff mode. |
| `w` | Show whitespace (spaces, tabs, missing final newline). |
| `h` / `l`, `0` | Scroll long lines sideways; `0` goes back to the start. |
| PageUp / PageDown | Scroll the details by a page. |

**5. Fix and rerun.** Edit with `e`, then rerun only what failed:

| Key | Action |
|---|---|
| `t` | Run all enabled tests. |
| `T` | Run only the tests that failed last time. |
| Enter | Run the selected test. |
| `D` | Run all tests in a [debug build](testing.md) with sanitizers, which names the cause of a crash. |
| `R` | Rerun failed interactive sessions with their recorded seeds. |
| `L` | Show the last job's stderr, for example a compile error. |

To pause and inspect variables, choose **Actions → Debug in debugger**. It opens
gdb or lldb with the selected test's input and waits for your breakpoints.
**Debug the prepared file in debugger** opens the current inlined file instead.
On the Stress screen, **Debug this failure in debugger** selects the highlighted
saved counterexample. All three actions suspend the UI and redraw on return;
none has a default key. See [Step through with a debugger](testing.md#step-through-with-a-debugger)
for commands to run, step and print values.

**6. Prepare a submission.** Press `u` (or choose **Actions → Prepare submission**)
to prepare at once with your configured defaults. To choose a profile, testing
and clipboard options first, choose **Actions → Prepare submission with options…**
or open the `submit-prep` form from the palette. The form has no default key.
The result reports preparation, testing and copying separately. “Prepared”
means a local file; you still submit it on the judge's website. Press `e` on
the result to open the prepared file, including when copying fails.

Choose **Actions → Debug the prepared submission** to prepare and test the
inlined file with the debug profile. It runs
`cpf --problem local:p submit-prep --debug --no-copy --events` on the live
screen, and the result confirms this was a debug preparation and the clipboard
was not touched. **Actions → Open prepared file** opens the current prepared
file in your configured editor, using the same path as `cpf submit-prep --path`.
It is dimmed with “no submission yet; prepare one first” until a file is
available. Neither action has a default key.

The command alternative to `u` is `cpf --problem local:p submit-prep --events`.
`y` prepares a source copy. See [Submit an inlined solution](submitting.md).
Press `v` on the result to open the judge's submission page.

**7. Mark it solved.** Choose **Actions → Set problem status…**, then choose
**solved** in the picker. The current status is marked and each choice has a
short explanation. The Workspace list reloads after applying the change.

![Status picker](images/generated/ui-status-picker.svg)

## Open pages in the browser

The Workspace preview and the Problem screen show the problem's URL, and a
submission result shows the judge's submit page. Press `v` to open it in your
browser, or click the URL. In the contest picker (`cpf contests`), `v` opens
the selected contest.

The UI captures the mouse, so the terminal's own link handling needs a
modifier key: hold Shift in WezTerm, Option in iTerm2 or Fn in Terminal.app.
URLs are marked as terminal hyperlinks (OSC 8), so terminals that support
them open the whole link even when the screen cuts it short. Turn this off
with `[ui] hyperlinks = false` in your user configuration; ASCII mode and
`TERM=dumb` turn it off too.

cpf opens pages with `open` on macOS and `xdg-open` on Linux, and only
`http` and `https` links. Windows cannot open links from the UI yet.

## Rerun tests while you edit

Press `W` on a problem to watch it: every time you save a source, test or
configuration file, cpf reruns the tests you ran last (all, failed or the
selected one). The Problem header shows `watching` and how many files it
observes. Press `W` again to stop, or on another problem to move the watch
there.

If a run is still going when you save again, cpf queues one rerun. Press `A`
to cancel the running job instead, so the rerun starts sooner. Results
started by a change show which file triggered them; a result whose inputs
changed afterwards is marked `stale`.

## Find a failing input with stress tests

Configure `[stress]` first (see [Find a failing input](stress.md)). Then, on
the Problem screen:

1. Press `S` to open the Stress screen. It lists the failures saved so far.

   ![Stress failures screen](images/generated/ui-stress.svg)

2. Press `n` to start a search. The form has the iterations, a time limit,
   the seed, keep-going and shrinking; leave a field blank for its default.
   Move between fields with Tab or the arrows, and press Enter to start.

   ![Stress search form](images/generated/ui-stress-form.svg)

   While it runs you see the iterations so far, the count of each outcome
   and the speed. `x` or Ctrl-C stops it; Esc goes back and leaves it
   running.

3. When a failure appears, select it and press `o` to see its input next to
   the expected (brute) answer. If shrinking ran, this is the smallest input
   it found.
4. Fix your solution (Ctrl-E edits without leaving the Stress screen), then
   press Enter on the failure to replay it with your current code. `b`
   replays it with the programs saved at the time of the failure instead.
5. Press `p` to keep the case as a regular test (`test add --from-stress`).
   Ctrl-T runs all tests without leaving the screen.

| Key | Action |
|---|---|
| `n` | New search. |
| `o` | Show the saved input and expected answer. |
| Enter / `b` | Replay with current sources / with the saved programs. |
| `p` | Promote the failure to a test. |
| `x`, Ctrl-C | Cancel the running search; repeat to kill. |
| Esc | Close the input, then go back to the Problem screen. |

## Debug an interactive problem

For a failed interactive test, press `I` on the Problem screen. The timeline
shows both directions of the dialogue between your solution and the
interactor.

![Transcript timeline](images/generated/ui-transcript.svg)

| Key | Action |
|---|---|
| `f` | Show both directions, or only one. |
| `g` / `G` | First / last event. |
| `n` / `N` | Next / previous gap or marker. |
| `D` | Jump to where the outputs diverged. |
| `P` | Play the transcript back against your current solution. |
| `B` | Play it back against the programs saved with it. |
| `E` | Play back eagerly, feeding input without waiting. |
| PageUp / PageDown | Scroll the selected chunk. |

Persistent sessions keep a transcript per case; see the
[playback limits](interactive.md).

## Keep several problems open

Work tabs keep up to nine problems or contests open. Each tab remembers its
screen, selection, filter and scroll, and can run its own job: leave a stress
search running in one tab while you test another problem.

![Three work tabs: a problem, a passed problem and a contest with its solved count](images/generated/ui-work-tabs.svg)

| Key | Action |
|---|---|
| Ctrl-N | Add the selected problem or contest as a tab. |
| Ctrl-W | Close the current tab. |
| Alt-1 … Alt-9 | Go to a tab. |
| Alt-Left / Alt-Right, `z T` / `z t` | Previous / next tab. |
| Alt-Shift-Left / Alt-Shift-Right | Move the current tab. |

Going to a tab only changes the view. Restoring tabs at startup and opening a
contest member also leave the workspace selection and `on_switch` hooks alone.
Press `s` on Workspace or Problem to switch explicitly; the palette also lists
`switch` as a UI action. A contest header has no Switch target. A successful
switch names the new selection in the note line. If a hook fails, the note
reports both the changed selection and the hook failure.

A contest tab lists its members with the number solved
(`3/7 ✓`); Enter opens a member inside the tab and Esc returns to the list.

Tabs are saved in the workspace and restored next time; jobs stop when you
quit. Closing a busy tab, or quitting with jobs running, asks first. The same
tabs are available from the shell:

```sh
cpf tabs                      # list
cpf tabs add cses:1068        # add a problem
cpf tabs add --contest abc086 # add a saved contest
cpf tabs go 2                 # view tab 2; selection is unchanged
```

By default two tabs run jobs at once and the rest wait as `queued`; change
it with `[ui.tabs] max_running` (1–9) in your user configuration.
`[ui] bell = true` rings the terminal bell when a background job finishes.

## Filter the list

Press `/` on the Workspace screen and type a query. The list updates as you
type; Enter keeps the filter and Esc clears it.

| Query | Shows |
|---|---|
| `graph` | Problems whose name, title or tags match the word (fuzzy). |
| `tag:dp` | Problems tagged `dp`. |
| `-status:solved` | Problems not marked solved. |
| `site:codeforces` | Problems from one site. |
| `tag:dp \| tag:greedy` | Either tag (`\|` is OR). |
| `(tag:dp \| tag:graphs) -status:solved` | Parentheses group terms. |

The same query language works in `cpf ls -q` and `cpf search`; see the
[organising guide](organising.md) for every field.

## Organise your problems

Choose **Actions → Set problem status…** or **Edit problem tags…** on a
problem. The title names the captured target, such as **Set status of 1-c**.
Type to filter with fuzzy matching: contiguous matches and word starts rank
first, and matching characters are highlighted. Move with arrows, PgUp/PgDn,
Home/End or the mouse. Enter or a click chooses a single value; Esc cancels
without changing anything.

The tags picker shows workspace tags and their problem counts. Current tags
are checked. Click rows or press Space to stage toggles; typing a new name
offers **Add tag "name"**. The change line previews additions and removals,
such as `+dp -greedy`. Choose **Enter apply** to apply them together, or Esc
to discard them.

![Tags picker with staged changes](images/generated/ui-tags-picker.svg)

**Actions → Locate problem notes…** opens the notes file in your configured
editor, just like **Edit solution**. If the file is absent, cpf creates it
from the normal notes template first; the note line explains this behavior.

The command palette remains available for typing any command.

Workflow statuses are `new`, `in-progress`, `solved` and `skipped`, plus any
you add in `[status] values`. Tags and statuses appear on the Workspace rows
and in filters. See [Organise your work](organising.md).

To put finished work away, choose **Actions → Archive problems** on the
Workspace screen (or `a`) for the archive form:

![Archive form](images/generated/ui-archive.svg)

Review the form, then press Enter to prepare the archive plan. The popup
names the captured problem or contest, shows what is copied and what happens
to the originals, and explains how to restore the snapshot. Click **Apply**
or press Enter to apply it; **Cancel** or Esc changes nothing.

![Archive Apply/Cancel confirmation](images/generated/ui-archive-confirm.svg)

## Apply and Cancel

Significant changes use the same popup in guided forms, the command palette
and task selection. The title names the action and captured target; the body
shows the CLI plan when available, affected paths relative to the workspace,
and an undo instruction. **Apply** starts focused for recoverable actions.
Click either button, use Left/Right/Tab to move focus and Enter to press it,
or use `a` for Apply and `c` or Esc for Cancel. PageUp/PageDown or the mouse
wheel scroll long plans. Cancel reports “Cancelled; nothing changed”.

An unrecoverable action says **Cannot be undone** in the warning style.
Type exactly `yes` to enable Apply (`YES` does not work); Cancel remains
clickable throughout. Alt-a and Alt-c are its direct button shortcuts so
ordinary letters remain available to the text field. No typed command flag
bypasses the UI review. If the captured workspace, target or plan changes,
Apply refuses and asks you to open the action again to plan again.

| Action / palette command | Confirmation | Undo / reason |
|---|---|---|
| Archive (`archive --apply`, including resume/close) | Apply/Cancel; exact `yes` if retirement/resume deletes omitted submission versions | `cpf restore <snapshot>`; discarded problem files remain in trash/quarantine. Omitted submission versions have no snapshot copy |
| Restore | Apply/Cancel | Archive the restored copy; existing destinations are refused |
| Fetch, including selected contest tasks | Apply/Cancel; exact `yes` if an existing Library Checker `checker.cpp` or oj.uz `attachments.zip` may be replaced | Earlier sample revisions and edited samples remain; register/enable them again. Old downloaded root-asset bytes have no local undo |
| Force-kill (repeat Cancel), quit or close a work tab with a running/queued job | Apply/Cancel | Open the tab and rerun the job; partial output may remain |
| `layout <layout> --apply` | Apply/Cancel, CLI move plan | Apply the previous layout again |
| `cache clear` | Apply/Cancel | Build-cache entries rebuild automatically |
| `prune` | Exact `yes` | Deletes inactive job history and evicts cache; does **not** prune archive snapshots |
| `clean --apply` | Exact `yes`, CLI plan | Deletes inactive job reports, transcripts and inputs, plus disposable cache |
| `quarantine purge --apply` | Exact `yes`, CLI plan | May delete user files omitted from the snapshot |
| `fsck --apply` | Exact `yes`, CLI inspection | Repairs/removes records, including orphan facts and malformed fetch journals, without a snapshot |
| `gitignore --write` | Exact `yes`, generated patterns | Replaces the managed block, which may contain user edits; outside bytes are preserved |
| Switch, mark/status, tag/untag, watch/cancel-on-change toggles | Immediate, note line | Switch or set the previous value again; untag/tag reverses tag edits |
| Tab navigation/reordering; close idle tab | Immediate | Reopen or move the tab again |
| Promote stress input; `test add/register/enable/disable` | Immediate, note line | Promotion creates a new test; `cpf test disable <id>` disables it. No CLI test-removal command exists |
| Open/view/edit/browser/notes, navigation, pickers, selection, comparisons, refresh | Immediate | Opening notes creates its template only if absent; editors keep their own save/undo behavior |
| Prepare submission (`stage_submit`), prepare with options (`submit_form`), debug prepared submission (`debug_submission`), open prepared file (`open_submission`) | Immediate | Preparation keeps a new version; opening uses the editor. Debug preparation leaves the clipboard untouched |
| Build/run/test/stress/replay, configured `cmd`, source copy | Normal job admission; first Cancel is immediate | New jobs/versions use exclusive destinations; configured programs have their configured behavior |
| Add/init/adopt, listen, metadata queries, doctor/config/completions, read-only archive/clean/fsck/layout/quarantine/fetch-history/gitignore | Immediate | Additions refuse existing destinations; inspection does not apply its plan. `archive`, `clean` and `fsck` previews skip recovery |

Every UI action descriptor has an explicit confirmation class. The current
CLI has no snapshot-pruning command and no command that removes test files or
a tag database; untag edits reversible tag membership. Automatically rebuilt
cache contents are recoverable; historical job outputs are not.
Archive delete cleanup quarantines discarded problem files, so omitted notes
or samples do not require `yes`. Submission versions in `.cpforge/submit/`
are omitted by default and are deleted when retiring a problem; include them
in the archive keep profile to retain a snapshot copy. Resume reviews those
remaining files too. A new fetched root asset or a changed resume inventory
after review refuses Apply and asks you to plan again.

## Fetch problems

Choose **Actions → Fetch problems** (or `F` on Workspace). Paste a problem
or contest URL; the detected target appears as you type. To use a saved HTML
page, choose **Browse / import html file** and select the file. Its canonical
or Open Graph URL fills the form when available; otherwise enter the original URL. Enable **Create an empty problem if fetching fails**
only when you want that fallback. Click **Fetch**, review the changes and
choose **Apply**, or **Cancel**. The result distinguishes fetched problems
from empty placeholders and refreshes Workspace; workspace selection stays
unchanged.

![Fetch form](images/generated/ui-fetch.svg)

Alternatives: `cpf fetch https://cses.fi/problemset/task/1068 --json --no-switch`,
`cpf fetch https://cses.fi/problemset/task/1068 --from-html saved.html --json --no-switch`,
or add `--create-on-failure` for an approved empty fallback.

Choose **Actions → Add local problem…** for a local task. Enter Name and Title,
choose Contest (or none), Language and Template, and check the displayed
destination. An existing destination is refused before running. Click
**Create**, or **Cancel**. The command alternative is
`cpf add new --title='A human title' --language=python --no-template`;
`--template path/to/template.py` selects a template file instead.

The file browser starts in the workspace or current problem directory. Type
a fuzzy filter, select a directory (directories come first) and press Enter
to open it; `..` goes to its parent. Enter on a file chooses it, and Esc
cancels. Paths are shown relative to the workspace when inside it.

**Browse contests** still opens the site form and contest picker.

## Run any command

Press `:` or Ctrl-P and type a command without the `cpf` prefix, for example
`status` or `ls --contests`:

![Command palette](images/generated/ui-palette.svg)

| Key | Action |
|---|---|
| Tab / click | Insert the highlighted suggestion (quote arguments when needed). |
| Up / Down | Choose a suggestion. |
| Ctrl-Up / Ctrl-Down | Recall earlier commands. |
| Enter | Run the line as typed; never accept a suggestion implicitly. |
| Esc | Close suggestions first, then the palette. |
| Ctrl-F | Open a form for the command instead. |

Suggestions fuzzy-match commands, aliases, options and argument values. For
example, type `switch 1` to find `1-a Theatre Square`, `1-b` and `1-c`; matching
also searches problem titles, while accepting a suggestion inserts its id.
Unfinished quotes and backslashes keep suggestions available as you type. The
selected row shows its description and the argument being completed, such as
`<problem>` or `--profile <name>`.

The line below the input previews what will run, including the resolved target
(for example, `Runs: cpf switch codeforces:1-c`), or explains a usage error before
you press Enter. UI actions are searchable by their menu labels too: find
“Set problem status…” and press Tab or click to open its picker. The entries
show their keys and destination; unavailable actions show the reason.

Commands from the palette run as if typed in the workspace, so `.` and a
missing problem mean the workspace selection set with `cpf switch` or `s`,
which may differ from the viewed problem. The palette shows
`Target: selection 1-c` and `Viewing 2-a` when different, or says there is no
selection. It freezes the target when you submit, so later switches cannot
redirect a queued command. An explicit target also works:
`--problem 1-c test --case sample-1`.

Commands that need confirmation show `Enter shows what will change` in the
preview, including when you explicitly type a CLI prompt-skipping flag.
The palette parses quotes like a shell but never runs one. Output stays on a
result screen you can scroll with PageUp / PageDown; Esc returns.

![Command result screen](images/generated/ui-result.svg)

The task forms use human labels, a collapsed **Advanced** fold and collapsed
**Command details** showing the literal argv. Enter activates the focused
control; use the labelled action button to run.

Ctrl-F keeps the generic clap forms: it turns `test`, `stress`, `fetch`, `archive`, `submit-prep`, `add`,
`tag` or `mark` into a form with one field per option and its help:

![Guided test form](images/generated/ui-form.svg)

| Key | Action |
|---|---|
| Tab, Up / Down | Move between fields. |
| Space | Toggle a flag. |
| Left / Right | Choose a value. |
| Enter | Review the final command; Enter again runs it. |
| Esc | Back to the form, then close it. |

## Compare runs

Choose **Actions → Open job History** (or `H` on Workspace or Problem) to
list past jobs:

![History screen](images/generated/ui-history.svg)

Enter opens an old result (read only). To see what changed between two runs,
mark one with `c` and press `C` on the other; `C` alone compares with the
previous run.

![Comparison screen](images/generated/ui-comparison.svg)

The comparison groups tests into changed, fixed and still failing; Enter
opens a test's diff from that run. Results whose files were pruned show
`not retained`.

## Check your setup

Choose **Actions → Doctor and config** (or `D` on Workspace) for the host
and configuration panel: the
compilers found, which limits work on this machine, and the configuration
files in effect with their values. Use it when a command cannot find a tool
or refuses a limit.

![Doctor and configuration screen](images/generated/ui-doctor.svg)

## Colors

Text uses your terminal's colors. Choose the `dark` (default), `light` or
`mono` preset in your user configuration, and change individual parts:

```toml
[ui.theme]
preset = "light"

[ui.theme.styles]
accent = "blue bold"
selection = "bg:#dce6f0"
```

![Light palette on the problems screen](images/generated/ui-light.svg)

A style is a foreground color, `bg:<color>` and modifiers such as `bold` or
`underline`; `none` clears a style. `NO_COLOR` or `--color never` uses mono
and ignores overrides. `cpf config show ui.theme` lists every style and where
it comes from. See the [full list of roles and presets](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#colors-and-styles).

## Choose your keys

Every action can be rebound in your user configuration (find it with
`cpf config paths`):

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

With this, Ctrl-A then `f` filters (the footer shows `leader …` while it
waits; a sequence times out after one second), Ctrl-T runs the tests, `W`
does nothing, and Ctrl-R enters a review mode that Esc leaves. Text fields
still get normal typing, Backspace, Enter and Esc first.

`"ctrl-x" = { command = "my-check" }` runs your `[commands.my-check]` for
the open problem. Key bindings belong in your user configuration; a
workspace `cpforge.toml` cannot set them. `cpf config check` and
`cpf config show ui.keys` validate and list them, and `?` in the UI shows the
keys in effect. See the [full action reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#configurable-ui-keys).

## All keys

Press `?` on any screen for grouped, runnable help, including any keys you
rebound. Select a row and press Enter to run it; unavailable rows explain why:

![Contextual help overlay](images/generated/ui-help.svg)

The [terminal reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#terminal-interface)
lists every key and form rule. Next, [organise the workspace](organising.md).

## Judge limits

The Problem header and Preview show the site's published limits, such as
`Judge: 1 s · 256 MiB`; absent limits say **not published**. Non-default modes
are named beside them. Wide workspace lists include a judge-limits column;
narrow lists hide that column while keeping their other content.

A selected test shows `time 12 ms (local stop 10 s)` or
`time 12 ms (judge limit 1 s)`, and `memory 3.1 MiB (judge 256 MiB)` when
memory is measured. A warning-styled `!` marks an over-limit run; selecting
it shows the measured value, judge limit and measurement basis. Warnings do
not change its verdict. **Actions → Run tests with options…** has **Judge
time** and **Judge memory** choices initialized from effective config.
`cpf ui --judge-memory enforce` passes that policy to solution commands.
The Stress view shows the final count and retained warning details, including
when every iteration passed. Memory fallback notices appear there too.
