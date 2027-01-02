# Command guide

Commands below describe the shipped CLI. Boolean flags default to off and
optional operands/values are unset unless a default is stated. Repeat a
repeatable flag with its value (`--case a --case b`), rather than supplying
several values after one flag. Unknown commands/options are usage errors (2).
Usage errors raised by a subcommand show that command's usage and help hint,
for example `Usage: cpf switch [OPTIONS] [REFERENCE]` and
`For more information, try 'cpf switch --help'.` Errors without a subcommand
keep the top-level usage. Machine error documents retain their raw messages;
usage and help are attached when rendering clap errors to stderr.

## Global options

```text
cpf [--color <auto|always|never>] [--problem <ref>] [--config <file>] <command>
cpf --help
cpf --version
```

- `--color` defaults to `auto`: color requires a terminal on stderr,
  `NO_COLOR` unset or empty, and `TERM` other than `dumb`. `always` and
  `never` override this. Human stderr prefixes and verdict tokens use
  restrained ANSI color; clap help/usage/errors follow the same choice.
  Machine output and all files remain uncolored.
- `--problem <ref>` selects one problem for the invocation: name,
  `local:<name>`, `site:<native>`, key, URL, unique native id, `.`, or `<contest>/<label>`. Otherwise selection
  uses the current problem directory, then the saved `switch` selection.
- `--config <file>` replaces the default user configuration for this
  invocation and disables hooks; workspace/problem layers still apply.
- `-h` / `--help` shows help at each command level; `-V` / `--version` is
  a top-level option. With no command, cpf prints help.

Global options may appear after the subcommand. `--problem` is rejected
with `fetch`, `listen`, `tabs`, `tag`, `untag`, `mark`, `archive`, `restore`, `quarantine`,
`cache` and `prune`; use target operands where available. `notes` and `edit` accept
it only without their own operands. It selects a problem, never a contest.

## Shell completions

```sh
cpf completions <bash|zsh|fish>
```

This prints a dynamic registration script and needs no workspace. Install it
for your shell:

- **bash:** add `eval "$(cpf completions bash)"` to `~/.bashrc`. (macOS's
  bash 3.2 cannot `source` a pipe or `<(...)` reliably; `eval` works with
  every bash version.)
- **zsh:** after `autoload -Uz compinit; compinit` in `~/.zshrc`, add
  `source <(cpf completions zsh)`.
- **fish:** run `cpf completions fish > ~/.config/fish/completions/cpf.fish`
  (create the completions directory first if needed).

TAB completes commands, flags, static values (including `config show` keys),
and names from the workspace containing the current directory: problem
names/keys and identities, contest/label references, contests, existing tags,
language profiles for the selected problem, registered test IDs and tab
numbers. Configured command names, languages and archive keep profiles are
also completed. `restore` completes archived snapshot IDs and paths; active
problem selectors exclude archived problems. Where supported by the shell,
candidates show titles, identities or tag counts.

Each TAB calls `cpf` again, so names stay current. Completion is read-only:
it never writes, takes or waits for a workspace lock, uses the network,
starts child processes or prompts. Outside a workspace, or when records or
configuration cannot be read, workspace candidates are silently omitted.
The already typed global `--config` and `--problem` selectors are ignored;
profile and test candidates use the current directory or saved selection.
Test completion reads catalog IDs without opening test inputs or answers.

Re-source the registration after upgrading `cpf` (bash and zsh do this on
shell startup with the lines above; regenerate the fish file). Its dynamic
completion protocol is tied to the installed version.

## Receiving problems from the browser

Install [Competitive Companion](https://github.com/jmerle/competitive-companion#installation)
([Chrome / Edge](https://chromewebstore.google.com/detail/competitive-companion/cjnmckjndlpiamhfimnnjmnckgghkjbl),
[Firefox](https://addons.mozilla.org/en-US/firefox/addon/competitive-companion/)),
open a workspace, then run:

```sh
cpf listen
cpf listen --port 10043 --once --switch
cpf listen --once --json
cpf listen --events
```

Click the extension's plus button on a problem or contest page. `listen`
receives one problem per request, without fetching anything from the network.
It binds only `127.0.0.1`, on port **27121** by default. Competitive Companion
tries 1327, 4244, 6174, 10042, 10043, 10045 and 27121 simultaneously, plus its
configured custom ports. Run only one receiver for a workspace. If a port is
occupied, use `--port` with another default port, such as 10043 (unavailable
resource exit 10). Custom ports must also be configured in the extension.

The command keeps running until Ctrl-C and prints one receipt line per stored
problem. `--once` exits after the first complete batch: a single unbatched
problem, or all distinct problems sharing a `batch.id`, up to its
`batch.size`. Duplicates within a batch reuse the previous response (200 for successful
storage, 500 for failure) and are stored only once.
Inconsistent batch sizes are rejected. An interrupted listener reports partial
batch counts. `--switch` selects each stored problem through `cpf switch`,
including matching tabs' `current`, the `active` link and trusted `on_switch`
hooks; the last stored problem is current. Without this flag the selection
stays as it was. `--json` writes a final `listen` report; `--events` streams a
header, one `problem_received` event per distinct problem, then a final report.
These two flags are mutually exclusive. Diagnostics and receipt lines go to
stderr, leaving stdout available for machine output.

Recognised problem URLs use fetch's identity registry, including sites without
a parser, and the same workspace path as `cpf fetch`. Other URLs, and missing
URLs, produce local problems: a lowercase ASCII slug of the title, or `problem`
when no portable slug exists, with `-2`, `-3`, etc. on collision. The active
workspace layout applies, just as for `cpf add`. URL and group are recorded in
`[problem]` metadata when supplied. New problems and refetches use fetch's
transaction engine, template creation, placeholder filling, edited-download
protection and `file_io_changed` warnings. Provenance source is `companion`,
with the SHA-256 of the received JSON, rather than a downloaded page.

Payload fields map as follows:

- `name` becomes the title; `tests` become samples in the supplied order,
  preserving the sent bytes. `timeLimit` is milliseconds and `memoryLimit` is
  converted from MiB to bytes. Omitted limits remain unavailable.
- File input/output names become `[config] io` for new problems, using the
  same portable component and collision checks as fetch. Standard I/O is the
  default. Regex input cannot be represented: it warns and leaves `io` unset.
- Interactive problems retain title, limits and kind, but sent tests are
  dropped with a warning to configure an interactor. cpforge cannot run them
  safely without that configuration.
- `testType: multiNumber` preserves the tests as sent. `languages` and unknown
  fields are ignored. Missing tests default to an empty list; missing
  `interactive` defaults to false. Titles are required. A batch never creates
  a workspace contest; creating contest membership may be added later.

Requests are handled sequentially, with each publication using the workspace
lock. A synchronous **200 with an empty body** means storage succeeded; storage
failure returns 500 and is included in the report. Bad requests return 4xx,
print one warning without the body and leave the listener running. Limits:
64 KiB of headers, **32 MiB body** (`listen::http::BODY_CAP`), 64 tests,
8 MiB per sample side, 10 seconds total read time and a 10-second write timeout.
`Content-Length` is required; chunked requests are unsupported. Names, file
paths, limits and batch sizes are validated before publication.

Only `POST /` with `Content-Type: application/json` is accepted (an optional
charset parameter is allowed). Web pages therefore need a CORS preflight;
`OPTIONS` receives 405 without CORS allow headers. HTTP(S) and other web page
Origins are rejected; only a missing Origin or `chrome-extension://` /
`moz-extension://` Origin is allowed. `Host` must be `localhost:<port>`,
`127.0.0.1:<port>` or `[::1]:<port>` for the listening port, preventing DNS
rebinding. No payload field is executed. Configured workspace templates and
explicitly enabled switch hooks follow the existing trust rules.

The UI Problems screen currently reloads on explicit refresh, rather than
watching filesystem changes. Refresh it to see newly received problems.
There is no UI listener in this command.

## Workspace and selection

```text
cpf init [<path>]
cpf layout [site|flat] [--apply]
cpf add <name> [--title <title>] [--contest <name>] [--label <label>] [--language <language>]
    [--template <file> | --no-template]
cpf current [--path]
cpf switch [<reference>]
cpf edit [<problem>] [--path]
```

`init` initialises an existing directory (default `.`). New workspaces use
real per-site folders, recorded in tool-owned `.cpforge/layout.toml` as
`schema = 1`, `layout = "site"`. Rerunning init preserves existing
configuration and layout, including older workspaces whose absent record
means flat.

`cpf layout` prints `layout: flat` or `layout: site`; `cpf doctor` also prints
it. `cpf layout site` or `cpf layout flat` prints a dry-run move list, problems
first then contests, sorted by key, followed by every refusal. Add `--apply`
to migrate under the workspace lock. Migration uses same-filesystem renames
and a roll-forward journal; the next locked command completes an interrupted
migration. It refuses occupied targets, invalid/unbound entries or groups,
unfinished transactions and running jobs before moving anything. Site local
names must fit 60 bytes. Existing configuration, durable keys and archive
snapshots stay unchanged. Empty groups are removed when returning to flat;
user files are never copied or deleted. Already in that layout prints
`layout: <x> (nothing to do)`. See [storage §5.10](contracts/storage.md#510-workspace-layout-command)
for refusal and crash rules. Changing the record by hand never moves files;
entries in the other layout remain findings.

`add` creates `problems/<name>` (flat) or `problems/local/<name>` (site)
with identity `local:<name>`. Local problem and contest names allow at most
60 bytes in site layout and 64 bytes in flat layout. `--language` records the
language and selects its configured template. Build/run stages may vary by
the problem identity’s site; see [per-site settings](contracts/config.md#66-per-site-settings). Omitted language uses the
effective default when available; a source is created only with a template.
`--contest` also registers contest membership; `--label` requires it and
otherwise no label is recorded. `current` prints the selected identity,
or its absolute canonical directory with `--path`. `switch` saves an existing
problem reference (see the grammar below) and runs configured
selection hooks. With `[workspace] active` configured, it also creates or
atomically re-points that relative editing link before hooks, including on a
repeated switch (an atomic swap of the old and new link; the link never points
anywhere else and is never missing, though on macOS a concurrent `readlink` may
briefly report "not a link" during the swap). A file or real directory at that
path is preserved with a warning; link failures leave the selection committed. Windows prints a note
that active links are not supported yet. `current --path` still prints the real
directory. Archive cleanup removes only a link matching the removed problem;
restore leaves it absent. `fsck --apply` repairs it against the saved selection,
and `doctor` shows its state. `gitignore` includes the configured link path.

Problem references resolve in this order: `.` uses the invocation selection;
http(s) URLs use the site's pure URL resolver; explicit identities and
`<contest>/<label>` use their existing exact rules; bare local names and durable
keys take precedence over short names. Otherwise a bare reference matches the
whole native id (the part after `site:`) of every workspace problem, first
exactly, then case-insensitively if there are no exact matches. A unique match
selects it; multiple matches refuse with exit 2, listing every candidate
identity and title in identity order. Prefixes and substrings never match.
For example, `1068` may select `cses:1068`; if `timus:1068` also exists:
`1068 matches cses:1068 (Weird Algorithm), timus:1068 (Sum); use one of these identities`.
A local problem named `1068` wins over both.

URL references only select existing workspace entries: there is no request or
creation. A supported problem URL missing locally names the derived identity
and suggests `cpf fetch <url>`. Unsupported URLs and recognised sites without
a problem form report that the problem was not found. A contest URL selects
the existing contest where contests are accepted (including `status`, tags
and `archive`); problem-only commands refuse it clearly. `fetch <url>` still
fetches from the URL.

With no reference, `cpf switch` opens a full-screen picker when stdin and
stderr are terminals and the `ui` feature is built. Rows show identity, title
and status, ordered by latest run or fetch activity, then name. Type to filter
with the shared query syntax (words, `tag:dp`, `-status:solved`, `OR`); Up/Down moves, Enter selects through the normal switch
path, and Esc/q cancels with the existing cancellation status (6), leaving the
selection unchanged. Without terminals or the feature, it fails with usage
status 2: `cpf switch needs a problem reference`, followed by accepted forms.

**Editing in one place.** Set `active` in the workspace's `cpforge.toml`:

```toml
[workspace]
active = "active"
```

After `cpf switch sum`, edit `active/main.cpp`; after `cpf switch other`, that
same path edits the mapped `other` problem. Files stay in their real
problem directory; the link's relative target follows the workspace layout.
`cd active && cpf test` also selects that real problem; an already running watch
keeps its original problem. Review or write the ignore entry with `cpf gitignore`
or `cpf gitignore --write`.

`edit` opens the solution files from anywhere in the workspace. Its optional
operand accepts the same references as `switch`, including URLs and unique
native ids (see the grammar above). Without an operand it uses global
`--problem`, then the current problem directory, then the saved `switch`
selection. An operand together with `--problem` is a usage error (2).

Files come from the effective target's `solution_files` when explicitly set;
otherwise `edit` uses only the solution target's sources, in declaration
order, excluding support files, tests and judge roles. Paths are absolute
under the problem directory. Missing files are passed to the editor to
create; cpf creates nothing. An empty list is refused with
`no solution files to edit` (7). Configuration errors have the same
diagnostics as `config show`.

The editor is `$VISUAL`, then `$EDITOR`, skipping empty or whitespace-only
values, then `vi` (`notepad` on Windows). Its value is split on whitespace
into a program and arguments, without a shell. All solution paths are
appended to one foreground invocation, with inherited stdin/stdout/stderr
and the current directory unchanged; cpf waits for it to exit. `--path`
instead prints absolute paths, one per line on stdout, and starts no
editor, for example `code $(cpf edit --path)`.

`edit` takes no workspace lock, performs no recovery, creates no job and
runs no hooks. It works on Windows. Exit statuses: 0 on success; 2 for
usage errors; 7 for configuration errors or an empty list; 8 for workspace
or selection errors, including no selected problem; 10 for an editor that
cannot be started, cannot be waited on, or exits unsuccessfully (an external
program infrastructure failure). A start failure names
the editor program.

## Work tabs

```text
cpf tabs [--json]
cpf tabs add [<ref>…] [--contest]
cpf tabs rm <n|ref>…
cpf tabs move <n> <m>
cpf tabs go <n>
cpf tabs clear
```

Tabs remember up to nine problems or workspace contests in order. All commands
require a workspace. `add` resolves the same problem references as `switch`
(name, canonical identity, key, URL, unique short name, `.`, or
`<contest>/<label>`); without a reference it adds the current problem.
`--contest` requires a contest reference. A reference naming a workspace
contest and no problem adds that contest automatically; a name naming both
requires `--contest` for the contest or a canonical problem identity.
`contest:<name>` also selects a contest explicitly.

Several references add in order, and the whole add fails with exit 2 before
publication if it would exceed nine tabs. Existing entries report
`already tab n` and succeed without duplication. Each new entry prints
`tab n: <kind> <name>`. The first new entry becomes current only when no tab
was current. Adding a tab does not switch the selected problem.

Positions start at 1. `rm` accepts positions or references; several positions
refer to the original listing. Removing the current tab selects its next
surviving neighbor, or the previous one when it was last. `move` shifts the
other entries and keeps the current tab attached to its target. A numeric
`rm` operand means a tab position; use a canonical identity to remove a
problem whose name is numeric.

`go` changes only the current tab. A problem tab prints its identity; a contest
tab prints its members through `cpf ls --contest <name>`. Neither changes the
workspace selection or `active` link, and neither runs `on_switch` hooks.
This replaces the former implicit switch for problem tabs. Exit codes remain
unchanged (0 on success, 2 for invalid positions, 8 for missing targets or a
workspace error). Use `cpf switch <ref>` to change the workspace selection.
`cpf switch <ref>` also makes a matching problem tab current, and continues
to treat numeric references as problem names.

The plain listing shows position, `*` for current, kind, name and workflow
status (`new` by default, `-` for contests). Empty lists print
`no tabs (cpf tabs add)`. `--json` applies to the listing only and emits the
schema-1 `tabs` document (report contract §6.1), with a nullable current
position and ordered entries. Its `status` is the stored `user_status` value
from `cpf status --json` (null when absent), and is null for contests and
missing targets.

The tool-owned record is `.cpforge/tabs.toml`, covered by `cpf gitignore`;
it is never stored in user configuration. Mutations publish atomically under
the workspace lock. A missing file means no tabs. Malformed files and unknown
versions fail with exit 8 and name the file (also before a switch changes
selection); `clear` explicitly replaces the
record with an empty list. Removed or archived targets remain listed as
`missing`; `go` on one fails with exit 8. `fsck` warns with
`cpf tabs rm <n>` and keeps these entries, including with `--apply`.

## Build, test and console run

```text
cpf build [--profile <name>] [--cache] [--no-cache] [--json | --events[=output]]
cpf test [--case <id>]... [--profile <name>] [--deadline <duration>]
         [--jobs <N>] [--cache] [--no-cache] [--watch | --json | --events[=output]]
cpf run [--profile <name>] [--deadline <duration>] [--cache] [--no-cache]
```

Compiler diagnostics in human output map an exact captured source-root prefix
back to the user's source folder, relative to the workspace. Captured output
and report documents keep the original compiler text.

`build` compiles the selected solution. `test` builds and judges enabled
catalog tests in order; `--case` runs exactly the named ids in supplied
order, including disabled tests on ordinary batch/interactive problems.
Repeated ids are allowed for ordinary tests. Grouped/output-only problems
refuse disabled selections. `run` builds then runs once with console I/O;
it accepts neither `--json` nor `--events`. `--profile` selects a configured
language profile; omitting it uses the target's default settings.

`cpf test --jobs N` runs up to N tests at a time, with N a decimal integer
from 1 to 4 (default 1). It applies only to this invocation; there is no
configuration key. Builds run first, test groups start in plan order, and
reports and per-test result lines retain that order. Interactive groups share
a weighted capacity gate, so fewer than N groups may run together. Parallel
runs may inflate wall times; human stderr says
`ran up to N tests at a time; wall times may be inflated` before the final
verdict. JSON, events and saved reports have no additional fields.
`--jobs` greater than 1 conflicts with `--replay-transcript` (exit 2).
`--watch` preserves the value for every rerun. Other commands reject `--jobs`.

`--deadline` is a positive duration such as `500ms`, `2s`, `1m`, from 1 ms
to 24 h after rounding. It overrides only solution execution, separately
for each two-pass run. With judge time enforcement, the published time is
the wall stop. Otherwise, without an override, configured `deadline_s` wins;
the run default is published time × 2 + 1 s, or 10 s without a published
finite time. The build default is 60 s. See [judging](judging.md) for
comparators, checker roles, limits and problem kinds, and the sections
below for reruns and transcript playback.

`--judge-limits <off|warn|enforce>` sets both published judge-limit policies
for one invocation. `--judge-time <mode>` and `--judge-memory <mode>` each
win over the combined flag, independently of flag order. All win over layered
`[judge_limits]` config; both default to `warn`. These flags are accepted by
`test`, `run`, `stress`, `submit-prep` (when testing), `interactor-test`, and
`ui` (passed to solution commands). Invalid values fail before execution and
list the allowed modes. `cpf config show --origin` shows effective modes and
sources.

Warnings compare solution CPU time (user + system, with labelled wall-time
fallback) and measured peak memory. They preserve verdicts and are grouped
once at the end of `cpf test`, with a count in the summary. No published
limit means no comparison; missing memory accounting produces one notice.
Time enforcement uses the exact published milliseconds as a wall stop;
`--deadline` still wins. Memory enforcement uses delegated Linux cgroup v2
or macOS sampled memory, with an explained warning-only fallback when
unavailable (including Windows). The smaller explicit limit of the same
mechanism applies; both requests are recorded. Judge memory never installs
`address_space`. Only solution runs receive judge limits; helper programs
keep their own settings. Debug profiles suppress both judge enforcement and
judge warnings. See the guide's [Judge limits](../book/src/testing.md#judge-limits)
section for examples and platform notes.

`--json` emits a finished job report. `--events` streams events;
`--events=output` also streams program output. `output` is the only value,
and requires `=`; `--events output` is not the value syntax. These modes
conflict. They are supported by `build`, `test`, `cmd` and `stress`;
`submit-prep` instead has a valueless `--events`. Cache flags and defaults
are described under [build reuse](#build-reuse-and-cache-maintenance).

`cpf test --watch` runs the selection once, then reruns after input changes
until interrupted. It watches the same source/support files, enabled test
inputs and answers, mapped submitted outputs, and selected judge-role files
that `status` fingerprints, plus the discovered configuration files and test
catalog. The watch set is recomputed after every job, so configuration can
add inputs. Each iteration has its own job id, report and persisted result;
its normal human output follows a rerun line:

```text
── change: problems/local/A/main.cpp (+0 more) ── 14:32:07
```

After each run, including a run that ends in an error, stderr prints one waiting
line with the current watch set size and problem key:

```text
── watching 8 files for A | Ctrl-C to stop ──
```

Both lines use `--` in place of `──` when the console locale is not UTF-8.

Polling uses metadata every 250 ms and waits for 200 ms of stability before
reporting changes, including atomic saves and briefly missing files. Changes
during a job leave it running and coalesce into at most one pending rerun.
`.cpforge/`, managed build/cache output, the configured HTTP cache directory,
and editor temporary files (`*~`, `.*.swp`, `.*.swx`, `4913`, `#*#`, `.#*`)
are excluded. A scan exceeding 20 000 entries refuses with a watch-set-too-large
diagnostic (8). Ctrl-C cancels an active job normally and exits the watch;
while idle it exits immediately, with the ordinary interrupted-job status
(Unix SIGINT, shell status 130; fallback 6). Individual test failures do not
end the watch. `--watch` conflicts with `--json`, `--events`, `--rerun`,
`--replay-transcript` and catalog subcommands (2). Windows uses the ordinary
pre-admission execution refusal (10).

## Step through in a debugger

```text
cpf [--problem <ref>] debug [--case <id> | --input <file> | --stress-failure]
    [--debugger lldb|gdb] [--submission] [--no-cache]
```

Build C++ with the built-in `debugger` profile and open a foreground debugger.
It loads the executable without starting it: set a breakpoint (`b main.cpp:14`)
and type `r`. Input options select a registered test (including a disabled test),
a file relative to the invocation directory, or the latest saved stress input.
With none, the program reads the terminal. lldb uses `target.input-path`; gdb
saves a shell input redirection with `set args` for the user's later `run`.
CPF snapshots selected input for the session. The debugger inherits the terminal;
Ctrl-C pauses the program, and there are no judge limits, CPF resource limits,
stream caps or deadlines. The CLI returns the debugger's own exit status;
configuration, workspace and build failures use CPF's usual exit table.

`--submission` uses the current prepared file; it refuses if none exists or the
prepared output is a directory. Breakpoints point to that prepared file.
Interactive and output-only problems refuse. Supported languages are C++ (`cpp`)
and Python (`python`); Python opens pdb without compiling. With file input, a
small pdb launcher preserves the terminal for debugger commands. Use `c` to
continue in pdb (`r` returns from a function).

The default is lldb on macOS, gdb on Linux when installed (otherwise lldb),
and MinGW gdb on Windows. `--debugger` selects a built-in template regardless
of configured templates. Missing tools produce installation guidance.
`cpf doctor` prints a `debugger:` line for the effective selection.

Configure `[debugger] argv = [...]`, or a language-specific
`[languages.cpp.debugger] argv = [...]` (also `languages.python.debugger`).
A matching site language override wins over the language and global settings.
Templates accept `{artifact}` and `{input}`; an input placeholder requires an
input selector. Arguments are literal argv, with no implicit shell; include the
debugger's own input-setting options and omit run commands to keep the initial
stop. The program operand follows the usual config-relative path rules.

The built-in C++ build is explicitly `g++ -std=gnu++23 -O0 -g -Wall …`,
independent of ordinary workspace compiler flags. To match include paths,
defines or another GCC-compatible compiler, override the full
`[languages.cpp.profiles.debugger.build] argv`. CPF appends
`-fdebug-prefix-map=<session sources>=<user source directory>` and
`-ffile-prefix-map` (GCC/Clang). Prepared builds map to the prepared file's
directory. Each debugger session builds afresh, outside job/cache retention;
`--no-cache` is accepted. Sources, input and artifact remain until the debugger
exits and are then removed. Build and launch preparation is reusable separately
from the terminal UI.

On the Problem screen choose **Actions → Debug in debugger** for the selected
test, or **Debug the prepared file in debugger**. On the Stress screen choose
**Debug this failure in debugger** for the selected saved failure. These actions
suspend the UI and redraw on return, and have no default keys. See the guide's
“Step through with a debugger” section for a gdb/lldb cheat sheet.

## Debug runs

Use `cpf test --debug` to look for crashes, out-of-bounds access and undefined
behaviour. `--debug` means `--profile debug`; using both flags is a usage error
(exit 2). The shorthand also works with `build`, `run`, `stress`, `cmd`,
`interactor-test`, `submit-prep` and `config show`. `cpf test --debug --watch`
keeps debug mode across reruns. The Problem screen's **D** action runs debug
tests; rebind `debug_tests` through the action registry.

The built-in profiles are:

- **C++:** `g++ -std=gnu++23 -O1 -g -fno-omit-frame-pointer
  -fsanitize=address,undefined -fno-sanitize-recover=all -D_GLIBCXX_DEBUG
  -D_GLIBCXX_DEBUG_PEDANTIC
  -D_LIBCPP_HARDENING_MODE=_LIBCPP_HARDENING_MODE_DEBUG -Wall`, followed by
  sources and `-o` artifact. AddressSanitizer leak checking is disabled with
  `ASAN_OPTIONS=detect_leaks=0:abort_on_error=0:symbolize=1`;
  `UBSAN_OPTIONS=print_stacktrace=1` adds UBSan stack traces. Existing values
  in your environment win over these built-in defaults. Explicit config env
  values still win over your environment.
- **Python:** `python3 -X dev -B {source}` (`python` on Windows).
- **Java:** `java -ea -cp {artifact_dir} {entry}` enables assertions.

On macOS, `g++` normally invokes Apple clang; the libc++ hardening define is
included for it. Install the command-line developer tools and use `cpf doctor`
to check your installed compiler and sanitizer runtime. On Windows, MinGW
builds use `-O0 -g` with the library debug defines and no sanitizers; bounds
checks and assertions remain useful. Build-cache keys include the selected
profile, so debug and ordinary artifacts stay separate.

Override a built-in profile in your user config or `cpforge.toml`, using the
usual stage merge rules. For example:

```toml
[languages.cpp.profiles.debug.build]
argv = ["clang++", "-std=c++23", "-O1", "-g", "-fsanitize=address,undefined",
        "-fno-sanitize-recover=all", "{sources}", "-o", "{artifact}"]
[languages.cpp.profiles.debug.run]
deadline_s = 120
# Optional explicit local limits; ASan needs a large virtual address space.
limits = { cpu_time = 90 }
```

Debug semantics depend on the solution profile's **name**, including when you
replace every built-in flag. Debug runs measure neither contest speed nor
contest memory usage. Published time limits do not produce verdicts. The
ordinary deadline is replaced by a safety deadline of `max(60 s, published
time × 20)`, or 60 s without a published time. `--deadline` wins, followed by
`deadline_s` in the debug profile's own run stage. A deadline from the base run
stage, globals or problem overrides is ignored. Hitting the safety deadline
still records `wall_deadline`; human output calls it the debug safety deadline.

Inherited `address_space`, `cgroup_memory`, `sampled_memory`, `job_commit` and
`cpu_time` limits are omitted. Limits explicitly set in the debug profile's own
run stage apply. Output caps, pids limits and workspace/byte quotas still apply.
The report records debug mode and the inherited limits that were omitted.
Checker, validator, interactor, brute and generator roles retain their own
settings and normal limits. Judge `profile` values (`simple` / `testlib`) are
separate from solution language profiles; they are never rewritten to `debug`
(the current judge-role schema does not accept `profile = "debug"`).

For a failed solution run, cpf scans a bounded stderr prefix for the first
AddressSanitizer, UBSan, libstdc++ debug or libc++ assertion diagnostic. Human
output and UI results show the finding, for example
`RE  heap-buffer-overflow (AddressSanitizer)`, and a location when it matches a
captured source file. The report keeps a typed finding and full stderr remains
in its existing capture. Detection is advisory and never changes the verdict.
Each report retains up to 16 findings and a dropped count. Stress findings
include iteration numbers.

`cpf doctor` builds and runs a tiny C++ program with the effective cpp debug
profile. Its `cpp debug: OK` or `cpp debug: failed (...)` line explains missing
compilers, rejected flags or runtime failures. Compilation and execution share
a 10-second safety deadline and run under the same supervision as tests. On
platforms where cpf cannot supervise runs yet (Windows), the line reads
`cpp debug: skipped (...)`. Doctor retains its existing text-only interface.

## Test catalog commands

```text
cpf test add (--input <file-or-> | --input-text <text>)
    [--answer <file-or-> | --answer-text <text>] [--id <id>] [--replace] [--disabled] [--group <name>]
cpf test add --from-stress <failure-id> [--group <name>]
cpf test register <input> [--answer <file> | --no-answer] [--id <id>]
cpf test ls
cpf test enable <id>
cpf test disable <id>
```

`add` copies a custom input and optional answer; either may be `-` for
stdin, but not both. Omitted answer means no reference answer. `--input`
is required except with `--from-stress`, which conflicts with both input
and answer and promotes saved failure evidence. On success `add` prints the new (or already promoted)
test id on stdout. `--group` assigns a declared
scoring group; it is available on `add`, including promotion, only.

`register` records existing files without copying them. Paths are relative
to the current directory, even with `--problem`; an omitted answer option
infers a sibling `.ans` if present. `--no-answer` suppresses inference;
`--id` overrides the default valid, available input stem. `ls` lists
registered tests, unregistered inputs and stray answers. `enable`/`disable`
edit the exact id. See [catalog details](#test-catalog-details).
Job options such as `--case`, `--profile`, machine output and playback
cannot be combined with catalog subcommands.

### Test catalog details

For an existing selected problem, `cpf test ls` lists registered tests, then
unregistered `*.in` candidates and stray `*.ans` files. It reads without a
workspace lock or recovery and reports invalid catalogs and unhealthy files.
The output is for people and is not a stable machine format. A named answer
is shown as `present` with a separate health error if it cannot be used;
`empty` requires a healthy zero-byte file, and `absent` means no answer was
registered.

`cpf test register tests/example.in` registers an existing input, using its
sibling `example.ans` if present and reporting that choice on stderr. Use
`--no-answer` to omit it, `--answer <file>` to choose one, or `--id <id>` when
the stem is invalid or already taken. Relative paths are resolved lexically
from the **current directory**, including when `--problem` selects a
different problem; absolute paths are also accepted for the same lexical
destination. There is no fallback to paths relative to that problem:
from the workspace root, for example, use
`cpf --problem A test register problems/local/A/tests/example.in`. Files can be
links to regular data; registration never copies or changes them.

`--input-text` and `--answer-text` carry literal text as one argument each,
including whitespace and trailing newlines. `--id` chooses a stable id;
`--disabled` creates it disabled. A duplicate id refuses without `--replace`.
Replacement publishes fresh files, then replaces the catalog entry; the
previous data files stay in `tests/`. `--replace` requires `--id`.

`cpf test add --input <file> [--answer <file>]` copies a new custom test and
prints its id (`custom-1`, `custom-2`, ...). Omit `--answer` for no reference
answer; an empty answer file is a present, empty answer. Either source may
be `-` for stdin, but both cannot be stdin. Paths are relative to the current
directory and may name streams, including FIFOs and links. Both sources are
captured with bounded memory in private OS temporary files before locking;
read errors publish nothing. Captures are removed on normal exit, including
failure; a crash can leave them for OS cleanup.

Published test files are never overwritten or deleted. A failure after input
publication reports the committed paths, that they are not registered, and
the failing step and cause. `cpf test ls` shows unregistered inputs as
candidates; a retry may allocate the next number. A durability warning means
the publication committed and the transaction continued.

`cpf test enable <id>` and `cpf test disable <id>` change registered entries
by exact id spelling. Discovery does not register or run files. Bare
`cpf test` builds the solution and judges enabled tests using frozen copies
of the inputs and answers.

Catalogs use ordered `[[test]]` tables; omit the tables for an empty catalog.
Discovery recognizes the literal lowercase `.in` and `.ans` suffixes and
pairs siblings by exact stem spelling; `register` infers a sibling the same
way and records every path with its exact on-disk spelling, refusing a name
that a case-insensitive filesystem would only match by case. A sibling already
named by an entry is not offered with a candidate. Collision keys still exclude paths
already reserved by either catalog role and determine candidate ordering
(with exact spelling breaking ties). Invalid portable filenames are reported
as diagnostics instead of offered for registration. These spelling choices
make discovery deterministic even on filesystems that distinguish case.

## Configuration inspection

```text
cpf config show [KEY] [--origin] [--json] [--profile <name>]
cpf config check [--tools]
cpf config paths
cpf doctor
```

`show` prints effective declarative values and derived defaults; an optional dotted `KEY` filters human output (for example `languages.cpp`). `ui.keys` and `ui.theme` have dedicated views. `--origin`
adds provenance, `--profile` selects a target profile, and `--json` emits
`config_show`. `check` validates all layers/languages/profiles/commands;
`--tools` also locates external programs without executing them (missing
tools are informative). `paths` lists discovered files and existence.
`doctor` starts with a configuration summary, then checks tools, runtime capabilities and cache status. A submission tool without a version check is explained here and by `config check --tools`, with the setting to add.
These commands create no jobs or workspace changes and run no hooks.
Only `show` accepts machine output; `doctor --json`, `check --json` and
`paths --json` are usage errors. See the
[configuration contract](contracts/config.md#10-cpf-config) for the inspection
schema and validation rules.

# Configured commands

`cpf test` and `cpf interactor-test` support interactive judging on Linux
and macOS.

```
cpf [--problem <ref>] cmd <name> [--profile <p>] [--json | --events[=output]] [-- <extra>...]
```

`cpf cmd <name>` runs `[commands.<name>]` from the user or workspace
configuration as a managed job, on Linux and macOS. On Windows it exits with
status 10 before creating a job. After completion, stderr shows a bounded,
escaped preview of both captured streams and `command exited with code N`.
Each stream preview keeps at most 20 lines / 4 KiB; summaries show at most 20
executions and 40 output lines in total, with an omission notice. A later
failed execution is kept in the preview. Complete
retained output stays in the job directory. JSON and events keep their usual
stdout framing.

```toml
[commands.hello]
argv = ["sh", "-c", "echo hi"]

[commands.bench]
needs_build = true
for_each_test = true
repeat = 3
argv = ["{artifact}"]
```

## Arguments

Arguments after `--` are appended unchanged to the configured `argv`, or to the
shell `args` of a shell command. They are never expanded: `{sources}` passed
after `--` reaches the program as the literal text `{sources}`.

The command runs after the workspace lock is released, so it may itself call
`cpf` (for example `cpf switch`).

## Context

A command needs a selected problem only when its fields require one: a problem
placeholder such as `{problem_id}` or `{problem_dir}`, `cwd.selector =
"problem"`, `needs_build` or `for_each_test`. Otherwise it needs no selection
and no language, and runs from anywhere inside the workspace. `--problem`
selects a problem for one invocation. `--profile` applies to the target
settings used by `needs_build` and `{entry}`.

`cpf cmd` must be run inside a workspace: job directories live under the
workspace's `.cpforge/runs/`. Outside a workspace it exits with status 8 and
creates nothing.

## Builds, tests and repetitions

- `needs_build = true`: the selected target is built once, before any run.
  `{sources}`, `{source}`, `{artifact}` and `{artifact_dir}` refer to that job's
  captured sources and build outputs. If the build fails, no iteration runs
  and the status is 3.
- `for_each_test = true`: one run per enabled test, in catalog order. The
  test's input and answer are frozen when the job starts; later edits do not
  affect the job. Each run reads the frozen input on stdin unless
  `stdin = "null"`. `{test_input}` and `{test_answer}` name the frozen files;
  using `{test_answer}` for a test without an answer is a plan error.
  With no enabled tests the command is refused with status 7.
- `repeat = N` (1 to 1000): each test (or the single command) runs N times,
  all iterations of one test before the next test. `{iteration}` is the
  1-based iteration number. Every iteration gets a fresh working directory.
- At most 10 000 runs may be planned, counting the build; a larger plan is
  refused with status 7 before anything runs. The report reservation must
  also fit 272 MiB (report contract §3.7); this can refuse a smaller plan.
- The first failed iteration (non-zero exit, signal, wall/CPU deadline, output or
  memory limit, or a run that could not start) skips all later iterations
  as `stop_policy`, unless `keep_going = true`.
- Ctrl-C stops before the next iteration; the remaining iterations are
  reported as `cancelled`, and on Unix `cpf` then exits by the same signal.

When a run leaves more than `retention.cwd_bytes` in its own working
directory, the directory is cleared and a `CwdOverflow` warning is reported.
This never turns a successful run into a failure. Working directories outside
the job (such as `cwd.selector = "problem"`) are never measured or cleared.

## Local limits and capabilities

Stage `limits` are explicit local settings, separate from published judge
limits. Linux supports `address_space = "1GiB"` (`RLIMIT_AS`) and
`cgroup_memory = "512MiB"` (`memory.max`, when cgroup v2 is delegated).
Use `systemd-run --user --scope -p Delegate=yes cpf …`, a container with a
delegated writable cgroup, or a CI-prepared directory. A shared cgroup is
never rearranged. Without delegation cpf keeps wait4 RSS accounting;
an explicit unsupported cgroup limit is a phase-3 configuration error (7),
before admission. After admission, setup or installation failure with that
limit makes the run `NotStarted{Limit(errno)}`; without the limit, a probe
or setup failure falls back with its reason recorded. Child placement
failure always makes the run `NotStarted{Limit(errno)}`.
Cgroup accounting includes cache and kernel charges. Swap is disabled
when supported and read back; otherwise the report says `swap:
not_limited`.

macOS supports `sampled_memory = "512MiB"`, comparing the sum of current
physical footprints of group members against the threshold with a 10 ms
target interval. Every footprint read checks process start time and group
membership before and after; an incomplete sample cannot trigger a limit.
Samples are sequential, count shared pages more than once, can miss short
spikes, and have unbounded overshoot. Descendants
that leave the group escape sampling. The reported primary peak is the
root's lifetime peak physical footprint (excluding descendants), or a
partial sampled root peak if the final read is unavailable. Windows' declared
mechanism is `job_commit`, but job execution and enforcement are unavailable.
All sizes accept integer bytes or binary/decimal size strings and round up
to pages with checked arithmetic.

`cpf doctor` reports cgroup memory accounting and limit availability with
reasons such as "not available to this process", "interface unavailable",
"accounting failed" or "unsupported platform", and probes macOS root physical footprint and
sampled memory limit support. Its probe changes no cgroup placement or
controllers; every installation is checked again per run. Exact capability
lines are execution contract §7.2.

`memory_limit` displays as `MLE` in both display profiles: macOS requires
a committed `memory_sample_limit` stop; Linux requires both `oom > 0` and
`oom_kill > 0` in the run leaf's `memory.events.local`, read after root
exit observation and before the session exit fact is recorded. A root
exiting 0 after a child OOM qualifies. Linux also reports
`oom_kill_observed{count, oom}` and the cgroup peak; a kill counter alone
keeps the ordinary outcome. Address-space failures keep ordinary outcomes.
Memory-limit solution/program failures exit 1, like `wall_deadline`;
build or judge-role failures retain their stage-specific result. A
committed earlier wall, output-budget or cancellation stop wins over memory;
a committed sampled stop survives later wall reconciliation. Interactive
verdicts use only the closed session facts (checkers design §6).

Linux also supports `limits.cgroup_pids = 256` (integer 1..=4 194 304,
cpf policy). It installs/readbacks `pids.max` on the run leaf, with `pids`
delegated and enabled along the memory-style owner path. It counts tasks,
including threads. A hit makes fork/clone fail with `EAGAIN`; the ordinary
program outcome decides. `pids_limit_hit{count, scope, provisional}` explains
hits from the root-exit snapshot: local events preferred, hierarchical only
if local events are absent, provisional unless the leaf was observed empty.
Missing support is a phase-3 refusal; macOS refuses (RLIMIT_NPROC is per user).
Memory support is optional for a pids-only request: optional memory setup
failure disables memory accounting and continues with the pids-enabled leaf.
Required ownership, containment and pids installation failures remain
`NotStarted{Limit(errno)}`; explicit memory requests retain strict failures.

`limits.cpu_time = 2` is integer seconds 1..=86 400, installed as
`RLIMIT_CPU` soft=request and hard=request+1. Duration strings/floats are
invalid. Linux supports it; macOS currently refuses it in phase 3 with
`not_validated` (the contract requires signal/accounting validation first).
Doctor reports pids/CPU capability and reasons. Each child inherits limits
but gets its own per-process CPU allowance, not a shared tree budget.
The report keeps requested and effective soft/hard values. `cpu_time_limit`
is `TLE`, "time limit (cpu)", exit 1 for solution/program failures. It is a
classification policy, not proof: root SIGXCPU or non-cpf SIGKILL **and**
waited user+system CPU (root plus waited descendants) ≥ soft − 100 ms
for SIGXCPU, or ≥ soft for SIGKILL. Evidence is
`cpu_limit{signal, cpu_us}`, never a stop fact. Earlier committed wall or
other stops win. After observation of a qualifying natural CPU exit, an
uncommitted wall trigger and later wall reconciliation cannot replace it;
the wall violation stays diagnostic. Memory wins over CPU when both natural
policies qualify; other eligible measured violations retain precedence.
Judges retain checker-failure and builds build-failure semantics.

## Test groups and checker overrides

Points scoring accepts `aggregation = "groups"`; comparison problems use
`scoring = { groups = true }`. Declare ≤ 64 `[[check.groups]]` with `name`,
integer `points` (0..=10⁹), `tests` id patterns (`*` only), `policy` (`min`
default or `mean`) and `requires` (any acyclic dependency graph). Tests may
instead declare `group = "<name>"` in `tests.toml`:
`cpf test add --input <file> [--answer <file>] --group <name>` records it
(also supported with `--from-stress`). Every enabled test must have exactly one assignment;
patterns within one group deduplicate, but assigning by both forms is an
error even for the same group. Empty groups/unmatched patterns, disabled
literal tests, unknown requirements and cycles refuse in phase 2.

Group fractions are score/scale, or 1/0 for pass/fail. Group value is exactly
`floor(10^9 * points * aggregate(fractions))` fixed-point units (one division,
checked i128). A requirement must be `full` by fractions, including zero-point
groups. Missing tests/scores or incomplete dependencies → `incomplete`;
otherwise unmet requirements → `blocked`, then `full`, `partial`, `zero`.
Only groups with all tests selected count toward total/max; selection is
`complete` or `partial`. Total full requires complete selection and every
counted group full. `scored` exits 0 iff full; compare problems keep ordinary
verdicts/exits while reporting the score. Group lines precede the total.
Blocked lines list complete requirement names in declaration order within
512 encoded bytes including the line feed, reserving space for
`… (+N more)` to count omitted non-full requirements (report §2.13).
See configuration §9.1.5 and report §2.13 for exact selection/state rules.

Batch `tests.toml` entries accept `check = { compare = <comparator> }` or
`check = { checker = "geometry" }`. Declare named checkers in
`[check.checkers.geometry]` using the ordinary checker role spec. At most 16;
only selected tests' used checkers build, once each. They inherit scoring
mode/scale; a compare override on a points problem gives scale/0. Answer
policy follows each effective judge; interactive overrides refuse in phase 2.
Human output marks overrides; reports include `tests[].check_override` and
nullable checker `name` in roles/judges. Stress ignores overrides and groups,
uses the problem's own judge. A checker is named in test summaries.

## Output and exit status

Human test lines show the verdict, elapsed time and measured memory, for example
`sample-1  OK   12 ms  3.1 MiB`. Wrong answers explain expected and actual
values once: `line 1, token 1: expected 3, got -1`, or
`expected 1 token, got 0 (first missing: 3)`. Runtime and limit failures name
the cause, such as `segmentation fault (SIGSEGV)`,
`stopped after 2.00 s (time limit 2 s)`, or `used 1.00 s CPU (limit 1 s)`,
without comparing incomplete output. Local memory allowances are hints;
`MLE` requires measured limit evidence. The summary merges verdict and count:
`WA  1/2 passed`. Default token comparison is implicit; other comparators and
checkers are named in the summary. Empty catalogs show how to add a test.
Debug findings precede result lines and comparisons. Non-interactive output
omits execution-count progress notices.

Human stress results start with the finding, for example
`wrong answer at iteration 0, seed 5`. They show the shrunk input size,
workspace-relative saved input path, expected and actual lines, and commands
`cpf stress --replay <id>` and `cpf test add --from-stress <id>` for saved
batch solution failures. Helper failures name the generator, brute force,
validator or checker and its exit cause. A clean search prints, for example,
`no failure in 500 iterations (seeds 1–500, 3.20 s)`. Detailed counters and
binary sizes remain available in the report. JSON and event schemas are
unchanged by human presentation.

Solution verdict tokens are `passed`, `wrong_answer`, `presentation_error`,
`scored`, `wall_deadline`, `cpu_time_limit`, `session_limit`, `idle`,
`output_budget`, `memory_limit`, `signal`, `nonzero_exit`; unchecked tests,
judge failures, cancellation and infrastructure keep their separate report
outcomes. CPU and wall TLE use distinct stored tokens (report §§2.5–2.8).

Machine output (`--json` and `--events`) is provisional until the first release.

`--json` prints the job report; `--events` streams job events (`--events=output`
also streams program output). The report lists each iteration's coverage and
one aggregate per test (one aggregate with `test: null` without
`for_each_test`): the number of iterations, how many succeeded, and the
minimum, median and maximum wall time of the successful iterations. For an even
count the median is the lower of the two middle values. Commands have no
answer comparison.

| Status | Meaning |
|---|---|
| 0 | every run succeeded |
| 1 | a run failed |
| 3 | the build failed (`needs_build`) |
| 7 | configuration or plan error, including a required problem that is not selected |
| 8 | workspace error: outside a workspace, an invalid `--problem` or saved selection, storage failures |
| 10 | a program could not be run or observed reliably |
| 11 | `--json` or `--events` output could not be written |

Cancellation exits by the signal on Unix (status 6 otherwise).

# Terminal interface

`cpf ui` opens a full-screen interface on stderr. Stdin and stderr must both
be terminals; otherwise it exits 2. Stdout is left available for redirection.
The `ui` Cargo feature is enabled by default; `--no-default-features` removes
the command.
Use `cpf ui --ascii` for plain borders, `#`/`-` gauges and ASCII symbols.
ASCII mode is automatic on `TERM=linux` and with a non-UTF-8 (or unset) locale;
locale precedence is `LC_ALL`, `LC_CTYPE`, then `LANG`.

## Colors and styles

The terminal UI uses the terminal's own foreground for normal text. Set
`[ui.theme]` in your **user** config (or its `--config` replacement), never
in workspace or problem config. Plain CLI output colors are unchanged.
Choose `preset = "dark"` (the default), `"light"` for a light terminal
background, or `"mono"` for bold, reverse and underline cues without colors.
Presets do not change your terminal's background or foreground settings.

```toml
[ui.theme]
preset = "dark"

[ui.theme.styles]
accent = "cyan bold"
text = "default"
failed = "white bold bg:red"
selection = "bg:#1e2830"
passed = "none"
```

Each override **replaces the entire role style** of the preset: foreground,
background and modifiers. A role is drawn over its surroundings, such as the
selected row or the pane's `text` style, so a color it leaves out shows the
surrounding one; write `default` or `bg:default` to force the terminal's own.
Styles are case-insensitive tokens separated by spaces, in any
order:

- Foreground: `black red green yellow blue magenta cyan white`, their
  `bright-<name>` variants, an integer `0`–`255`, `#rrggbb`, or `default`
  (the terminal's foreground). `gray` aliases `white`; `dark-gray` aliases
  `bright-black`. Names are the 16 ANSI colors, so `white` is the terminal's
  light gray and `bright-white` its brightest white.
- Background: `bg:<color>`, accepting every foreground color form, including
  `bg:default` (the terminal's background).
- Modifiers: `bold dim italic underline reverse`.
- `none`: no style of its own (the surroundings show); it must stand alone.

Empty strings, duplicate foregrounds/backgrounds or modifiers, unknown
roles, keys, presets and invalid values are errors with their config location.
Use `cpf config check` to validate and `cpf config show ui.theme` to see every
role's normalized effective style and its `preset` or `user` origin; `--json`
includes the same origins with user file locations. Inspection describes the
configured palette independently of the command's color policy.

| Role | Used for | Dark | Light | Mono |
|---|---|---|---|---|
| `accent` | Keys, headings, gauge | `cyan bold` | `blue bold` | `bold` |
| `brand` | Title chip | `black bg:cyan bold` | `bright-white bg:blue bold` | `bold reverse` |
| `text` | Normal text | `default` | `default` | `none` |
| `dim` | Secondary text | `white dim` | `bright-black dim` | `dim` |
| `border` | Borders | `bright-black dim` | `bright-black dim` | `dim` |
| `warning` | Warnings, gauge near limit | `yellow bold` | `magenta bold` | `bold` |
| `running` | Running items | `blue bold` | `blue bold` | `bold` |
| `selection` | Selected row | `bg:bright-black` | `bg:254` | `bold reverse` |
| `solved` | Solved workflow | `green` | `green` | `none` |
| `trying` | Trying workflow | `yellow bold` | `magenta bold` | `bold` |
| `review` | Review workflow | `blue bold` | `blue bold` | `bold` |
| `todo` | Other workflow statuses | `white dim` | `bright-black dim` | `dim` |
| `passed` | Passed, succeeded, OK chips | `bright-white bg:green bold` | `bright-white bg:green bold` | `bold reverse` |
| `limit` | Time, session, memory limit chips | `bright-white bg:yellow bold` | `black bg:yellow bold` | `bold reverse` |
| `neutral` | Cancelled, not run, unchecked, skipped, empty chips | `bright-white bg:bright-black bold` | `bright-white bg:bright-black bold` | `bold reverse` |
| `verdict-running` | Running verdict chip | `bright-white bg:blue bold` | `bright-white bg:blue bold` | `bold reverse` |
| `failed` | Other verdict chips | `bright-white bg:red bold` | `bright-white bg:red bold` | `bold reverse` |
| `over-limit` | Gauge at or over limit | `red bold` | `red bold` | `bold` |
| `diff-received` | Received differences | `bright-white bg:red underline` | `black bg:217 underline` | `underline reverse` |
| `diff-expected` | Expected differences | `bright-white bg:green underline` | `black bg:157 underline` | `underline reverse` |

With `COLORTERM=truecolor` or `24bit`, dark uses selection `bg:#1e2830`,
passed/expected background `#1e4631`, limit background `#53411d`, and
failed/received background `#52252d`. Light uses selection `bg:#dce6f0`,
received background `#f4c7ce` and expected background `#c6efce`. Foregrounds
and modifiers stay as in the table. Explicit RGB overrides are used exactly
as written even without truecolor detection; this is the user's choice.

When color is disabled by a nonempty `NO_COLOR`, `--color never`, or the
existing automatic terminal checks, the UI forces mono and ignores **all**
overrides. This preserves visible selection and verdict cues. An explicit
`preset = "mono"` with color enabled does apply overrides. `--ascii` remains
independent of the theme.

URLs are OSC 8 hyperlinks by default. Set `[ui] hyperlinks = false` in the
user config to disable them; `--ascii` and `TERM=dumb` also disable them.
Hyperlinks preserve the displayed text and clipping. While mouse capture is
active, terminals generally require a modifier to handle clicks: hold Option
in iTerm2 or Fn in Terminal.app.

## Work tabs

`cpf ui [<problem>]` restores the ordered problem and contest tabs in
`.cpforge/tabs.toml`, using the same record as `cpf tabs`. With no record it
opens one implicit tab, without writing the record until you add a tab. An
explicit problem selects its existing tab, or adds one if fewer than nine are
open. At the limit it opens the problem temporarily in the current tab and
shows a notice, preserving the saved targets.

Each tab remembers its screen, selection, filter, scroll, detail tab and logs
for this session. A contest tab shows only its members; Enter opens a member
inside the tab, and Back returns to that member list. Adding, closing,
reordering and selecting tabs saves the record. Navigation, including startup
tab restoration, opening problems and contest members, and `cpf tabs go`,
never changes the workspace selection or runs `on_switch` hooks.

The highlighted row, viewed problem and workspace selection are independent.
Workspace rows mark the selection with `◆` (`*` with `--ascii`). The header
names the selection, or says `Selection none`. On Problem, a matching selection
has a compact `◆` (`[*]` in ASCII); otherwise the header shows
`Viewing 2-a · Selection 1-c` (ASCII uses ` | `).

Press `s` on Workspace to switch to the highlighted problem, or on Problem to
switch to the viewed problem. Contest headers have no Switch target. The
rebindable `switch` action also appears in palette completions: enter `switch`
without arguments to run this UI action. `switch <ref>` retains CLI meaning.
Explicit switches run FIFO through `cpf switch`, updating the selection and
link and running hooks exactly once. The note says `Switched to 1-c`; a hook
failure says `Switched to 1-c; on_switch hook failed: …`. The selection stays
changed when a hook fails, and the workspace list reloads.

Two or more tabs show a top bar with running/stress, queued, passed, failed,
counterexample and missing badges. The current tab stays visible when space is
short; click a tab to select it. A single tab retains the existing layout.
Jobs continue in other tabs. A background completion posts one footer line
until the next key; `[ui] bell = true` also rings the terminal bell (default
`false`). `[ui.tabs] max_running = 2` limits simultaneous job tabs to two
(range 1–9). Further jobs wait FIFO with a `queued` badge; cancelling a queued
job removes it. Each admitted child retains its own `--jobs` setting. Watches
belong to their tabs, and a workspace refresh updates every tab.

Closing the last tab clears the record and returns to the implicit workspace
tab; only quitting leaves the UI. Tabs whose problem or contest no longer
exists are left out when the UI opens (with a notice) and are removed from the
record the next time the UI saves it.

Closing a tab with a running or queued job asks for confirmation. Quitting with
jobs asks once and lists the affected tabs; Enter cancels them all and exits,
Esc keeps the UI open. Jobs stop with the UI. Editors and console runs suspend
the entire interface while background children continue.

| Keys | Action |
|---|---|
| Alt-1..9 | Select work tab 1–9 (`tab_go { n }`) |
| Alt-Left/Right | Previous / next work tab (`tab_prev`, `tab_next`) |
| `z T` / `z t` | Previous / next work tab sequences |
| Ctrl-N | Add selected workspace problem or contest, or shown problem (`tab_add`) |
| Ctrl-W | Close current work tab (`tab_close`) |
| Alt-Shift-Left / Alt-Shift-Right | Move current work tab left / right |

These actions are rebindable in `[ui.keys]` and listed in help. Ctrl-N avoids
the existing stress-control Ctrl-T test action. The `z` sequences avoid the
transcript's `g` first-event action. Text editors retain printable characters,
including sequence prefixes and Alt-number characters.

Palette commands retain CLI target semantics: `.` and a missing problem use the
workspace selection. Before submission, problem commands show
`Target: selection 1-c` and `Viewing 2-a` when different; no selection is
reported explicitly. The target is frozen when Enter submits the command, so
a later switch cannot redirect queued jobs or a reviewed destructive command.

## Screens and controls

Click a row to select it and focus its pane. The wheel scrolls the pane under
its pointer; clicking a tab selects it. Drag the vertical list/detail divider
to resize it between 25% and 75%; the width lasts for this UI session. Below
100 columns panes stack, and Workspace offers Problems and Preview tabs.
Mouse capture is restored on exit, panic and editor/console suspension.

The Workspace screen groups problems by workspace contest, listing problems
that belong to none last under **No contest**, shows the last verdict,
workflow status and tags, and marks source/test changes since the last completed
run with `*`. Its preview shows the problem URL, available limits, test count,
the latest report and the first lines of notes. The Problem screen shows the
problem URL and latest completed test report, grouped score rows and selected-test execution/checker details. Narrow
terminals stack the test list and detail panes; the layout supports 80×24.
The detail tabs are Diff (expected answer and received stdout with line numbers),
Input, Stderr (the solution capture), and Checker (judge messages and stderr
from the report). The diagnostic's first difference is brought into view,
including its column on long lines; `…` (`.` in ASCII mode) marks horizontally cut edges.
Changed tokens are highlighted on that line. Files load when a tab/test is
selected, from frozen job inputs and the report's capture paths. Each file read
is capped at 1 MiB, with `... N more bytes` for the rest. Missing or pruned files
show `not retained`. Invalid UTF-8 and control bytes are escaped as `\xNN`;
line endings remain visible so a missing final newline can be distinguished.

Press `v` (web) on a Workspace problem row or the Problem screen to open its
page. Submission results show and open `submit_url`, falling back
to the problem URL. In the contest picker, Tab focuses the list and `v` opens
the selected contest. Clicking a displayed problem or submission URL opens it
too. `v` preserves the existing Problem `w` whitespace binding.
The command palette offers `open_url`; `[ui.keys]` can rebind the same action.
Only HTTP(S) URLs are accepted. Opening uses `open` on macOS or `xdg-open` on
Linux in a background supervised helper with a ten-second deadline and an inline
result notice; Windows reports that link opening is not supported yet.

Space opens **Actions** for the selected item. Right-click a row or click
**Actions** at the start of the footer for the same menu. In forms and contest
task lists, Space keeps editing text or toggling checkboxes; use the footer
or right-click instead. Workspace headers fold with h/Left, unfold with Right,
and toggle when clicked.

The menu captures its target by identity. Its sections contain item actions,
screen/problem actions, then workspace actions. Rows show the effective key;
unavailable actions remain dimmed with a reason and never execute. Use arrows
or the mouse to select, Enter or click to run, an entry's shortcut to run it,
typing to fuzzy-filter, and Esc to close. A leading / explicitly starts
filtering when the first letter is also a shortcut. `?` opens the same
runnable descriptors, grouped by section.

The clickable footer, menus, help and table below use the shared descriptors
and effective binding resolver. A unit test checks the table against the default
bindings. Actions without a default key remain in menus. Status, tags and notes
currently open the palette with their command and captured target prefilled;
the palette remains available for every command.

<!-- ui-keys:start -->
| Screen | Keys | Action |
|---|---|---|
| Problem | `` | Debug in debugger |
| Problem | `` | Debug the prepared file in debugger |
| Stress | `` | Debug this failure in debugger |
| Problem | `a` | Add test… |
| Problem | `` | Run tests with options… |
| Workspace, Problem, Stress | `` | Run tests… |
| All | `` | Go to problem… |
| Problem | `` | Go to test… |
| Stress | `` | Go to stress failure… |
| Stress promotion review | `enter` | Apply promotion to test |
| Stress promotion review | `esc` | Back to previous screen |
| Contest picker | `space` | Actions |
| Contest picker | `` | Help |
| All | `space` | Actions |
| All | `` | Add local problem… |
| All | `` | Browse contests |
| Workspace, Problem | `` | Edit problem tags… |
| Workspace, Problem | `` | Locate problem notes… |
| Workspace, Problem | `` | Set problem status… |
| Workspace | `s` | Switch workspace selection |
| Problem | `s` | Switch workspace selection |
| Guided form | `v` | Open page in browser |
| Guided form | `e` | Open prepared file |
| Workspace | `v` | Open page in browser |
| Problem | `v` | Open page in browser |
| Submission result | `v` | Open page in browser |
| Contest picker | `v` | Open page in browser |
| Contest tasks | `v` | Open page in browser |
| Contest picker | `up` | Move selection / scroll detail |
| Contest picker | `down` | Move selection / scroll detail |
| Contest picker | `pgup` | Scroll detail by a page |
| Contest picker | `pgdn` | Scroll detail by a page |
| Contest picker | `home` | First row |
| Contest picker | `end` | Last row |
| Contest picker | `enter` | Open contest tasks |
| Contest picker | `esc` | Back to previous screen |
| Contest picker | `tab` | Focus list / query |
| Contest picker | `ctrl-c` | Cancel active job or quit |
| Contest picker | `q` | Quit |
| Contest picker | `r / ctrl-r` | Refresh contests |
| Contest tasks | `up` | Move selection / scroll detail |
| Contest tasks | `down` | Move selection / scroll detail |
| Contest tasks | `pgup` | Scroll detail by a page |
| Contest tasks | `pgdn` | Scroll detail by a page |
| Contest tasks | `home` | First row |
| Contest tasks | `end` | Last row |
| Contest tasks | `enter` | Fetch selected tasks |
| Contest tasks | `esc` | Back to previous screen |
| Contest tasks | `tab` | Focus list / query |
| Contest tasks | `ctrl-c` | Cancel active job or quit |
| Contest tasks | `space` | Toggle selected task |
| Contest tasks | `a` | Select all tasks |
| Contest tasks | `n` | Select no tasks |
| Workspace | `W` | Toggle watch for selected problem |
| Workspace | `A` | Watch: cancel running job on change |
| Workspace | `F` | Fetch problems |
| Workspace | `a` | Archive problems |
| Workspace | `D` | Doctor and config |
| Workspace | `H` | Open job History |
| Workspace | `enter / l` | Open problem / fold contest |
| Workspace | `right` | Unfold contest |
| Workspace | `h / left` | Fold contest |
| Workspace | `t` | Run all tests |
| Workspace | `/` | Filter (query: words, tag:dp, -status:solved, OR) |
| Workspace | `e` | Edit solution |
| Workspace | `r` | Refresh workspace |
| Problem | `W` | Toggle watch for selected problem |
| Problem | `A` | Watch: cancel running job on change |
| Problem | `u` | Prepare submission |
| Problem | `` | Prepare submission with options… |
| Problem | `` | Debug the prepared submission |
| Problem | `` | Open prepared file |
| Problem | `H` | Open job History |
| Problem | `S` | Open stress failures |
| Problem | `I` | Open retained transcript timeline |
| Problem | `t` | Run all tests |
| Problem | `T` | Run failed tests |
| Problem | `D` | Run tests in debug mode |
| Problem | `enter` | Run selected test |
| Problem | `R` | Rerun failed sessions |
| Problem | `e` | Edit solution |
| Problem | `y` | Prepare source copy |
| Problem | `tab / shift-tab` | Switch pane focus |
| Problem | `[` | Previous detail tab |
| Problem | `]` | Next detail tab |
| Problem | `h / left` | Scroll detail horizontally |
| Problem | `l / right` | Scroll detail horizontally |
| Problem | `0` | Reset horizontal scroll |
| Problem | `d` | Diff mode |
| Problem | `w` | Show whitespace |
| Problem | `pgup` | Scroll detail by a page |
| Problem | `pgdn` | Scroll detail by a page |
| Problem | `esc` | Back to previous screen |
| Live | `A` | Watch: cancel running job on change |
| Live | `ctrl-c` | Cancel active job or quit |
| Live | `x` | Cancel; repeat to kill |
| Live | `esc` | Back to previous screen |
| History | `c` | Mark / unmark job |
| History | `C` | Compare marked / previous job |
| History | `enter` | Open job result |
| History | `esc` | Back to previous screen |
| Comparison | `enter` | Open compared test |
| Comparison | `esc` | Back to previous screen |
| Command result | `up / k` | Move selection / scroll detail |
| Command result | `down / j` | Move selection / scroll detail |
| Command result | `pgup` | Scroll detail by a page |
| Command result | `pgdn` | Scroll detail by a page |
| Command result | `esc` | Back to previous screen |
| Stress | `n` | New stress search |
| Stress | `enter` | Replay with current programs |
| Stress | `b` | Replay with retained programs |
| Stress | `p` | Confirm promotion to test |
| Stress | `o` | Open saved / minimized input |
| Stress | `tab / shift-tab` | Switch pane focus |
| Stress | `pgup` | Scroll detail by a page |
| Stress | `pgdn` | Scroll detail by a page |
| Stress | `ctrl-c` | Cancel active job or quit |
| Stress | `x` | Cancel; repeat to kill |
| Stress | `esc` | Back to previous screen |
| Stress form | `tab / down` | Next form field |
| Stress form | `up / shift-tab` | Previous form field |
| Stress form | `enter` | Start stress search |
| Transcript | `f` | Cycle all / S to I / I to S |
| Transcript | `g` | First event |
| Transcript | `G` | Last event |
| Transcript | `n` | Next gap or marker |
| Transcript | `N` | Previous gap or marker |
| Transcript | `P` | Play back with current programs |
| Transcript | `B` | Play back with retained programs |
| Transcript | `E` | Play back eagerly |
| Transcript | `D` | Jump to report divergence offset |
| Transcript | `pgup` | Scroll detail by a page |
| Transcript | `pgdn` | Scroll detail by a page |
| Transcript | `esc` | Back to previous screen |
| Form | `tab / down` | Next form field |
| Form | `up / shift-tab` | Previous form field |
| Form | `space` | Toggle flag / choose value |
| Form | `left` | Previous value |
| Form | `right` | Next value |
| Form | `enter` | Run command / review confirmation |
| Form | `pgup` | Scroll detail by a page |
| Form | `pgdn` | Scroll detail by a page |
| Form | `esc` | Back to previous screen |
| All | `: / ctrl-p` | Open command palette |
| Palette | `ctrl-f` | Open guided form for typed command |
| Workspace, Problem, Live, History, Comparison, Command result, Stress, Transcript | `j / down` | Move selection / scroll detail |
| Workspace, Problem, Live, History, Comparison, Command result, Stress, Transcript | `k / up` | Move selection / scroll detail |
| Workspace, Problem, Live, History, Comparison, Command result, Stress, Transcript | `L` | Show last job stderr |
| All | `?` | Help |
| All | `esc` | Back to previous screen |
| All | `q` | Quit |
| Palette | `tab` | Complete selected command |
| Palette | `up` | Move selection / scroll detail |
| Palette | `down` | Move selection / scroll detail |
| Palette | `ctrl-up` | Previous command in history |
| Palette | `ctrl-down` | Next command in history |
| Palette | `enter` | Run command / review confirmation |
| Palette | `esc` | Back to previous screen |
| Confirmation | `enter` | Run command / review confirmation |
| All | `ctrl-c` | Cancel active job or quit |
| All | `x` | Cancel; repeat to kill |
| Workspace | `T` | Run failed tests |
| Problem | `r` | Refresh workspace |
| Live | `t` | Run all tests |
| Live | `T` | Run failed tests |
| Live | `r` | Refresh workspace |
| Form review | `down` | Move selection / scroll detail |
| Form review | `up` | Move selection / scroll detail |
| Form review | `pgdn` | Scroll detail by a page |
| Form review | `pgup` | Scroll detail by a page |
| Confirmation | `pgdn` | Scroll detail by a page |
| Confirmation | `pgup` | Scroll detail by a page |
| Confirmation | `esc` | Back to previous screen |
| Picker | `down` | Move selection / scroll detail |
| Picker | `up` | Move selection / scroll detail |
| Picker | `enter` | Select problem |
| Picker | `esc` | Back to previous screen |
| Picker | `q` | Quit |
| Picker | `ctrl-c` | Cancel active job or quit |
| Form review | `?` | Help |
| Stress | `ctrl-e` | Edit solution |
| Stress | `ctrl-r` | Refresh workspace |
| Stress | `ctrl-t` | Run all tests |
| Stress | `ctrl-T` | Run failed tests |
| Stress | `ctrl-esc` | Back to workspace |
| Stress | `ctrl-j / ctrl-down` | Move test selection |
| Stress | `ctrl-k / ctrl-up` | Move test selection |
| Submission result | `y` | Close submission result |
| Submission result | `q` | Close submission result |
| Submission result | `esc` | Close submission result |
| Guided form | `pgup` | Scroll detail by a page |
| Guided form | `pgdn` | Scroll detail by a page |
| Guided form | `up` | Move selection / scroll detail |
| Guided form | `down` | Move selection / scroll detail |
| Form review | `enter` | Run command / review confirmation |
| Form review | `esc` | Back to previous screen |
| All | `alt-left / z T` | Previous work tab |
| All | `alt-right / z t` | Next work tab |
| All | `alt-1` | Go to work tab 1 |
| All | `alt-2` | Go to work tab 2 |
| All | `alt-3` | Go to work tab 3 |
| All | `alt-4` | Go to work tab 4 |
| All | `alt-5` | Go to work tab 5 |
| All | `alt-6` | Go to work tab 6 |
| All | `alt-7` | Go to work tab 7 |
| All | `alt-8` | Go to work tab 8 |
| All | `alt-9` | Go to work tab 9 |
| All | `ctrl-n` | Add selected problem or contest as a work tab |
| All | `ctrl-w` | Close work tab |
| All | `alt-shift-left` | Move work tab left |
| All | `alt-shift-right` | Move work tab right |
<!-- ui-keys:end -->

## Configurable UI keys

Put `[ui.keys]` in the user config (`cpf config paths` lists its location),
or the user file selected with `--config`. Workspace `cpforge.toml` files
cannot set it. See [the configuration contract](contracts/config.md#98-ui-key-bindings)
for the value forms, overlays, modes and validation rules. `cpf config check`
validates the bindings and lists only your own, with their origin;
`cpf config show ui.keys` displays every effective binding with default/user
origins, and `cpf config show ui.keys --json` includes origin metadata.

Lookup uses active mode, screen, user global, default screen, then default
global. `"none"` removes a binding from its own scope. Text fields receive
printable characters, Backspace, Enter and Esc first. Esc always leaves a mode.
Sequences contain up to four keys separated by spaces. `leader` expands to
`ui.keys.leader`; help displays the expanded spelling, such as `ctrl-a f`.
The footer shows the pending prefix. After about 300 ms, a popup lists the
effective continuation keys and their labels. Its timeout stays suspended
while visible. Press a continuation or click a row to run it; Esc or an
unbound key closes it without running anything.

Action strings use the shorthand values below. Inline action tables require
exactly the listed parameters; aliases accept no parameters. Boolean parameters
use TOML booleans, `columns` is a signed 32-bit integer, and playback `mode`
is one of `current`, `preserved`, `eager`. Actions retain their screen semantics;
binding a screen-specific action elsewhere does not create that screen's state.
The `?` overlay shows the effective keys for its screen; the full action
vocabulary is listed below.
The table is checked against the Rust catalogue by unit tests and
`python3 scripts/check-ui-actions.py`.

<!-- ui-actions:start -->
| Action | Parameters | String shorthand | Description |
|---|---|---|---|
| `add_test` | — | `"add_test"` | Add test… |
| `run_options` | — | `"run_options"` | Run tests with options… |
| `choose_tests` | — | `"choose_tests"` | Run tests… |
| `go_problem` | — | `"go_problem"` | Go to problem… |
| `find_test` | — | `"find_test"` | Go to test… |
| `find_failure` | — | `"find_failure"` | Go to stress failure… |
| `actions` | — | `"actions"` | Actions |
| `unfold` | — | `"unfold"` | Unfold contest |
| `add` | — | `"add"` | Add local problem… |
| `contests` | — | `"contests"` | Browse contests |
| `set_status` | — | `"set_status"` | Set problem status… |
| `tags` | — | `"tags"` | Edit problem tags… |
| `notes` | — | `"notes"` | Locate problem notes… |
| `switch` | — | `"switch"` | Switch workspace selection |
| `tab_next` | — | `"tab_next"` | Next work tab |
| `tab_prev` | — | `"tab_prev"` | Previous work tab |
| `tab_go` | n: 1..9 | `{ action = "tab_go", n = 1 }` | Select work tab (1-9) |
| `tab_add` | — | `"tab_add"` | Add selected problem or contest as a work tab |
| `tab_close` | — | `"tab_close"` | Close work tab |
| `tab_move_left` | — | `"tab_move_left"` | Move work tab left |
| `tab_move_right` | — | `"tab_move_right"` | Move work tab right |
| `select_all` | — | `"select_all"` | Select all tasks |
| `select_none` | — | `"select_none"` | Select no tasks |
| `palette` | — | `"palette"` | Open command palette |
| `guided_form` | — | `"guided_form"` | Open guided form for typed command |
| `move` | down: bool | `{ action = "move", down = false }` | Move selection / scroll detail |
| `select_test` | down: bool | `{ action = "select_test", down = false }` | Move test selection |
| `workspace` | — | `"workspace"` | Back to workspace |
| `last_stderr` | — | `"last_stderr"` | Show last job stderr |
| `help` | — | `"help"` | Help |
| `quit` | — | `"quit"` | Quit |
| `interrupt` | — | `"interrupt"` | Cancel active job or quit |
| `complete` | — | `"complete"` | Complete selected command |
| `recall` | previous: bool | `{ action = "recall", previous = false }` | Recall command history |
| `accept` | — | `"accept"` | Run command / review confirmation |
| `back` | — | `"back"` | Back to previous screen |
| `watch` | — | `"watch"` | Toggle watch for selected problem |
| `cancel_on_change` | — | `"cancel_on_change"` | Watch: cancel running job on change |
| `fetch` | — | `"fetch"` | Fetch problems |
| `archive` | — | `"archive"` | Archive problems |
| `doctor` | — | `"doctor"` | Doctor and config |
| `history` | — | `"history"` | Open job History |
| `open_url` | — | `"open_url"` | Open page in browser |
| `open` | — | `"open"` | Open problem / fold contest |
| `fold` | — | `"fold"` | Fold contest |
| `debugger` | — | `"debugger"` | Debug in debugger |
| `debugger_submission` | — | `"debugger_submission"` | Debug the prepared file in debugger |
| `debugger_failure` | — | `"debugger_failure"` | Debug this failure in debugger |
| `debug_tests` | — | `"debug_tests"` | Run tests in debug mode |
| `run_tests` | failed: bool | `{ action = "run_tests", failed = false }` | Run all tests |
| `filter` | — | `"filter"` | Filter (query: words, tag:dp, -status:solved, OR) |
| `edit` | — | `"edit"` | Edit solution |
| `refresh` | — | `"refresh"` | Refresh workspace |
| `stage_submit` | — | `"stage_submit"` | Prepare submission |
| `submit_form` | — | `"submit_form"` | Prepare submission with options… |
| `debug_submission` | — | `"debug_submission"` | Debug the prepared submission |
| `open_submission` | — | `"open_submission"` | Open prepared file |
| `stress` | — | `"stress"` | Open stress failures |
| `timeline` | — | `"timeline"` | Open retained transcript timeline |
| `run_selected_test` | — | `"run_selected_test"` | Run selected test |
| `rerun` | — | `"rerun"` | Rerun failed sessions |
| `copy_source` | — | `"copy_source"` | Prepare source copy |
| `focus` | — | `"focus"` | Switch pane focus |
| `detail_tab` | next: bool | `{ action = "detail_tab", next = true }` | Next detail tab |
| `horizontal` | columns: i32 | `{ action = "horizontal", columns = 1 }` | Scroll detail horizontally |
| `left_edge` | — | `"left_edge"` | Reset horizontal scroll |
| `diff` | — | `"diff"` | Diff mode |
| `whitespace` | — | `"whitespace"` | Show whitespace |
| `page` | down: bool | `{ action = "page", down = false }` | Scroll detail by a page |
| `cancel_job` | — | `"cancel_job"` | Cancel; repeat to kill |
| `mark` | — | `"mark"` | Mark / unmark job |
| `compare` | — | `"compare"` | Compare marked / previous job |
| `new_search` | — | `"new_search"` | New stress search |
| `replay` | preserved: bool | `{ action = "replay", preserved = false }` | Replay with current programs |
| `promote` | — | `"promote"` | Confirm promotion to test |
| `open_input` | — | `"open_input"` | Open saved / minimized input |
| `field` | previous: bool | `{ action = "field", previous = false }` | Next form field |
| `toggle_value` | — | `"toggle_value"` | Toggle flag / choose value |
| `choose_value` | next: bool | `{ action = "choose_value", next = true }` | Next value |
| `direction` | — | `"direction"` | Cycle all / S to I / I to S |
| `boundary` | last: bool | `{ action = "boundary", last = false }` | First event |
| `marker` | previous: bool | `{ action = "marker", previous = false }` | Next gap or marker |
| `playback` | mode: current \| preserved \| eager | `{ action = "playback", mode = "current" }` | Play back with current programs |
| `divergence` | — | `"divergence"` | Jump to report divergence offset |
| `move_up` | — (alias) | `{ action = "move", down = false }` | Move selection / scroll detail |
| `move_down` | — (alias) | `{ action = "move", down = true }` | Move selection / scroll detail |
| `page_up` | — (alias) | `{ action = "page", down = false }` | Scroll detail by a page |
| `page_down` | — (alias) | `{ action = "page", down = true }` | Scroll detail by a page |
| `prev_tab` | — (alias) | `{ action = "detail_tab", next = false }` | Previous detail tab |
| `next_tab` | — (alias) | `{ action = "detail_tab", next = true }` | Next detail tab |
| `scroll_left` | — (alias) | `{ action = "horizontal", columns = -1 }` | Scroll detail horizontally |
| `scroll_right` | — (alias) | `{ action = "horizontal", columns = 1 }` | Scroll detail horizontally |
| `first` | — (alias) | `{ action = "boundary", last = false }` | First event |
| `last` | — (alias) | `{ action = "boundary", last = true }` | Last event |
| `prev_marker` | — (alias) | `{ action = "marker", previous = true }` | Previous gap or marker |
| `next_marker` | — (alias) | `{ action = "marker", previous = false }` | Next gap or marker |
| `prev_field` | — (alias) | `{ action = "field", previous = true }` | Previous form field |
| `next_field` | — (alias) | `{ action = "field", previous = false }` | Next form field |
| `run_failed_tests` | — (alias) | `{ action = "run_tests", failed = true }` | Run failed tests |
| `recall_previous` | — (alias) | `{ action = "recall", previous = true }` | Recall command history |
| `recall_next` | — (alias) | `{ action = "recall", previous = false }` | Recall command history |
<!-- ui-actions:end -->

Tests run as a child of the current `cpf` executable with `test --events`,
explicit `--problem`, the UI's `--config` when supplied, and `--color never`.
The working directory and environment are inherited. The UI process itself does
not initialize the job supervisor. Only one test job runs at a time.
Cancellation sends SIGINT on Unix, then SIGKILL; Windows terminates the child
(job commands currently refuse on Windows before admission).

Nonzero times always have at least one gauge mark, with their numeric value shown.
Live rows show run classes and measured time, with a checking state after a
successful solution run. Verdicts come from the final report. The completed
job returns to Problem and preserves the selected test by id if it still exists.
If a historical report was opened while the job ran, it stays visible with its
historical marker; the footer still announces the completed job.
The footer shows the job id, verdict summary and elapsed time. Sequence gaps,
drops and cut streams are marked; after a cut stream the UI tries the job's
persisted `report.json`. Newer streams use only a supported schema-1 or schema-2 final report.
Schema-1 events do not carry a test plan: queued test ids are available for
explicit case selections; all-test jobs discover rows as runs start.

`e` reads the configured solution files (falling back to the solution sources)
from `config show --json`; it never infers a filename. The UI restores the
terminal before starting `$VISUAL`, else `$EDITOR`, else `vi` on Unix or
`notepad` on Windows. Editor strings such as `code -w` are split on whitespace,
without a shell, and the file path is appended as one argument. The editor
inherits the foreground terminal. On return the UI re-enters, redraws and
reloads status, including the edited-since-run marker.

`y` runs `submit-prep --source-copy --json`, without `--copy` or `--no-copy`,
so configuration controls clipboard copying. The result screen displays the
version id, files and clipboard outcome, or the refusal; Esc closes it.
This action prepares source files as described under [Submission](#submission).

Metadata comes from `ls --json` and `status --all --json`. Notes use the read-only
`notes --path --json` document and a bounded file prefix. These documents omit
current limits, catalog test counts and report locations, so those preview
values use the latest retained test report and are unavailable before the first
completed run. Retained reports supply group/subtask assignments and effective
run deadlines. The UI does not infer verdicts or read internal workspace records.

## Watching tests

`W` in Workspace or Problem toggles watching for the selected problem. `W` on
another problem moves the watch there. Esc returns to Workspace and leaves the
watched problem active; navigating alone does not move the watch. The Problem
header shows `watching` and the number of currently observed files. Missing
inputs remain watched so creating them also triggers a run.

Watch uses the same declared sources, support files, enabled test inputs and
answers, judge inputs and configuration as `cpf test --watch`, including its
exclusions and debounce. Polling and declaration reads run on an owned thread.
Jobs remain ordinary `test --events` children. The UI limits declaration and
judge-selection evidence reads to 1 MiB; unreadable or oversized selection
evidence stops watch instead of silently changing its inputs.

A stable change reruns the last selection for that problem: all tests, failed
tests from the latest report, or the explicitly selected test. If no selection
has been used, it runs all tests. If the failed selection is empty, the footer
explains that no tests can be rerun. Changes during a job queue one rerun; later
changes coalesce into it. The watch settings line shows `A`, which toggles
**cancel on change**. When enabled, a change requests cancellation once and the
rerun starts after the child exits and its final report has been recovered.
It never forces termination automatically; `x` remains available to do so.

Watch results show the first triggering path, `+N more`, and local time. Runs
started manually while watching say `manual run`. Inputs changed after a run
started mark its result `stale`; it remains marked until a rerun completes.
Labels stay with retained results for the current UI session. Scan-size and
I/O errors stop watching and appear in the footer. Quit stops and joins the
poller as well as cleaning up the owned child.

## History, comparison and command palette

`H` opens History from Workspace (all problems) or Problem (that problem).
The filter header shows the problem key and its title when present
(`<key> — <title>`, with `-` in ASCII mode), or `all problems`. Titles are
cleaned for display and clipped to the available terminal width.
It considers the newest 500 retained job ids, newest first; reports load only
as rows become visible, through workers. Missing reports are omitted and an
unreadable report gets an error row. Reads are capped at 1 MiB. The columns show
job id, local start time (time only at compact widths), command, problem,
verdict chip, passed/total and elapsed time. Enter opens a retained report in
Problem with a **historical job · read-only** header. Run keys still invoke the
current sources. Esc returns to History and then to the screen that opened it.

In History, `c` marks or unmarks a job (up to two). `C` compares the marked pair,
or the selected job with its previous readable job of the same problem and command among
the retained listing. Different problems are refused in the footer. The
comparison groups tests as regressed, fixed, still failing, still passing,
added, removed, changed test, changed limits/config, or not comparable.
Changed frozen input/answer digests take precedence over code regressions.
Effective target configuration, installed execution limits, role capture
identities and the judge fingerprint supply comparison evidence; missing
identity or undecided verdicts are explicitly not comparable. The comparison
header shows the problem key and title (when present) before the job short ids,
with the same title cleaning, clipping and ASCII separator as History.
Execution spec digests are not part of comparability evidence, because every
spec includes its own job's paths. The UI reads retained per-run `spec.json`
files and compares program, argv, environment and cwd relative to the run
directory after replacing job directory prefixes and job/run ids with fixed
placeholders. Per-terminal environment variables are ignored. Equal invocations
show no note; differences or unavailable
specs (including pruned or unreadable files and cached builds without a spec)
add "run argv/env may differ" to comparable verdict rows. Missing specs never
fail a comparison. Current source and test files are never read to fill gaps
in a historical report. Enter opens the selected test's
Diff in the newer job, or the older job for a removed test. Esc returns to
comparison and then History.

`:` or Ctrl-P opens the command palette from any screen when a text input is
not focused. Type a command without the `cpf` prefix. Completion comes from
this binary's clap tree, including subcommands, aliases and documented options.
Up/Down choose a suggestion, Tab completes it, and Enter executes. Ctrl-Up/Down
recall the last 50 commands, held only in memory. Quotes and backslash escapes
split arguments; there is no expansion and no shell invocation. Esc closes
the input. `ui` is refused.

Compatible `test`, `build` and `stress` jobs use the live screen with plain
`--events`. `--json` and output-event modes are refused there. `run` suspends
the UI like the editor and runs in the foreground with inherited terminal I/O.
It keeps the user's `--color` arguments. Ctrl-C reaches the foreground child;
after it exits, `[exit N — press Enter to return]` waits for Enter before the
UI re-enters and redraws. Other commands display a
scrollable result pane with the exit code, stdout and stderr, each bounded at
1 MiB; truncation is labelled and controls/non-UTF-8 bytes are escaped.
Up/Down or PageUp/PageDown scroll, and Esc returns to the preceding screen.
Non-zero exits and refusal envelopes remain visible inline, including the
Windows job refusal (exit 10).

Applying an archive, clean or quarantine purge first executes its read-only
plan form. A failed plan prevents execution. After reviewing the plan, type
exactly `y` and Enter to apply. `prune` and `cache clear` have no plan form;
the palette shows their exact argv and requires the same confirmation.
PageUp/PageDown scroll the argv and plan, and Esc cancels. Read-only archive,
clean and quarantine plans can be run directly. Every invocation uses the
runner, inherited working directory/environment, the UI configuration when
supplied. Captured commands also use `--color never`.

## Guided forms, submission, fetch, archive and inspection

In the palette, Ctrl-F opens a guided form for `test`, `stress`, `fetch`,
`archive`, `submit-prep` (also `submit`), `add`, `tag` or `mark`. Existing
arguments populate the fields. Unsupported options or nested commands remain
in the palette with an explanation. Tab/Shift-Tab or Up/Down select a field;
type text, use Space for flags, and Left/Right for choices. List fields use
the palette's quoting rules. Space also toggles an optional valueless option.
Each field displays clap's help and validation errors. Clap validates values,
required arguments, groups and conflicts before execution. Enter reviews the
final argv, including the UI configuration and `--color never`; a second Enter
runs it. PageUp/PageDown scroll the argv. Esc leaves review, then returns to
the preceding screen. Job forms use plain `--events` on the live screen;
other commands have captured output.

On Problem, `u` prepares the submission at once with configured defaults,
using `submit-prep --events`. **Actions → Prepare submission with options…**
opens the existing form to choose a profile, testing and clipboard options;
the palette also offers this form for `submit-prep`.
**Actions → Debug the prepared submission** runs
`submit-prep --debug --no-copy --events` for the viewed problem. Its result
identifies the debug preparation and confirms the clipboard was not touched.
**Actions → Open prepared file** opens the current submission in the configured
editor, resolving the same path as `submit-prep --path`. It is dimmed with
“no submission yet; prepare one first” when no prepared file is available.
These three actions have no default key. The live screen
shows stage executions and supports the usual cancellation keys. The final
result shows the published version (if any), artifact test result, publication
and clipboard outcome. The UI also reads the retained job report after exit;
missing reports and child refusals, including Windows exit 10, appear inline.
Configuration must select stage mode; otherwise the child's refusal of
`--events` is shown. `y` continues to request source copy explicitly.

On Workspace, `F` opens the task fetch form. Its URL accepts the command's
site problem or contest URL. A saved HTML file may be selected with the file
browser; empty fallback creation is an explicit checkbox. Fetch uses `--json` and shows committed (created or updated), unchanged,
conflicting and failed problems, then refreshes Workspace. Fetch history has
captured text output because it has no machine document.
The fetch form has a `--create-on-failure` toggle. Without it, a failed
new problem shows a hint to rerun with the toggle. A created placeholder
is shown as failed with "placeholder created", and Workspace marks it
`not fetched`.

`a` opens the archive plan form, initially selecting the highlighted problem.
The plan shows each problem, destination, cleanup decision, file classes,
counts, sizes, omissions and warnings. Review it and type exactly `yes`, then
Enter to apply. Other words refuse execution. Apply includes `--plan HASH`
from that successful plan, so a changed plan refuses instead of applying.
The result lists snapshots and cleanup outcomes, and prints resume/close
commands for transactions that need finishing. Esc cancels confirmation.
An oversized, truncated or failed plan cannot enable apply. The palette's
separate general command confirmation continues to use `y`.

`D` opens a read-only panel with capabilities, toolchains, limits support,
configuration files in effect and effective values. It invokes `doctor`,
`config paths`, and `config show --json`; the first two have text output.
PageUp/PageDown scroll results; Esc returns. Children and file reads use
workers. Captured output and retained report reads are bounded at 1 MiB,
and controls and non-UTF-8 bytes are escaped. All screens support monochrome
display and 80×24 or 160×48 terminals.

## Stress and shrinking

Press `S` on Problem to open the saved failures from `stress ls --json`.
The list shows failure ids, classes, sizes (when the saved manifest records
one), seeds, creation times and retained-program availability. `test ?` means
promotion history is unknown: schema 1 does not expose a failure-to-test link.
Malformed and unreadable entries and command refusals appear inline.

`n` opens a small search form. Tab or Up/Down selects a field, Backspace edits,
Enter starts, and Esc closes the form. Iterations, time, seed, keep-going,
shrinking and shrink budgets use the command's clap defaults; blank values
remain unset and use configuration. Sizes come from `[stress.size]`; the
command has no CLI size override. Searches run `stress --events` as jobs.
The live display shows observed retired iterations, counts for each outcome
class and a Sparkline of observed iterations per second over the last 60
seconds. Effective iteration/time budgets are available in the final report,
not in schema-1 events. Elapsed live time is measured by the UI. Gaps and drops
mark incomplete live observations; final reports replace those counts.
Saved failures refresh during saves and after each stress job.

Enter replays the selected failure with current sources; `b` uses
`--replay-binaries` when all programs were retained. The final report says
whether the saved class reproduced. When a report contains shrinking, its
view shows attempts, accepted improvements, final size and stop reason.
Retained `shrink/<attempt>.json` summaries recover the accepted-step history;
missing summaries are labelled. Wide panes use a step chart and narrow panes
use bars. Shrinking is a bounded size-guided search, without a minimality claim.

`o` opens the saved input and the expected/brute answer when its manifest
records one. On the original failure of the shown shrink job it opens the
best input, including retained staging or best-attempt files if publication
failed. Reads use the contract's saved-failure layout, are capped
at 1 MiB per file and escape controls and invalid UTF-8. Tab changes pane focus;
PageUp/PageDown scroll. Esc closes the input, then returns to Problem.

`p` confirms the failure id, then runs `test add --from-stress ID` with its
output captured (bounded, escaped). On exit 0 the single test id it prints is
shown and recorded for the session, and Problem refreshes; any other exit shows
the status and first stderr line inline. Schema 1 has no failure-to-test link,
so promotion history from earlier sessions is shown as unknown.
Windows job refusals (exit 10) are also shown inline. Cancellation, repeated
cancellation, cut-stream report recovery, `L`, `?` and quitting use the same
rules as test jobs. Esc leaves an active stress job running.

## Interactive transcript timeline

Interactive tests add a Transcript detail tab with session verdicts, exits,
directional byte counts, duration and the first retained chunks. Press `I` on
a test with a retained transcript to open its timeline. Non-interactive tests
keep the ordinary detail tabs.

The timeline places solution → interactor and interactor → solution in two
columns, with relative timestamps, byte counts and escaped previews. Read chunks
and successful partial forwards are distinct rows. Pauses longer than 100 ms,
dropped-record gaps, EOF, destination closes and process exits have marker rows.
The bottom pane shows the selected chunk; PageUp/PageDown scroll its bytes.
Reads run in background effects, capped at 8 MiB total and 1 MiB for each raw
direction. Truncation and corrupt/unknown records appear inline; parsing stops
at the first invalid record. The session report's gapped/failed status remains
visible even when metadata could not be finalized.

| Key (timeline) | Action |
|---|---|
| `j`/`k`, Down/Up | Select the next/previous row |
| `f` | Cycle all, solution → interactor, interactor → solution |
| `g` / `G` | First / last visible event |
| `n` / `N` | Next / previous gap or marker |
| `P` | Run `test --replay-transcript JOB/TEST` |
| `B` | The same playback with `--replay-binaries` |
| `E` | The same playback with `--eager` |
| `D` | Jump to the shown playback report's divergence byte offset |
| Esc | Return to the source test |

Playback uses the existing Live screen and child runner with `--events` and
`--color never`. It is a diagnostic heuristic; the timeline shows the outcome
and separate termination comparison. Matching prefix rows dim, and the chunk
containing the first unequal or absent solution byte is highlighted. Extra
output maps to the solution EOF marker. `D` clears the direction filter to reveal
that row. Offsets outside the retained prefix are reported without guessing.
Refusals (including Windows job refusal) and child failures appear inline.
Esc from Live returns to the timeline while playback continues; after the
report arrives, Esc from the timeline returns to the original test report.

# Interactive tests

`cpf test` runs each selected test of an interactive problem as one connected
solution/interactor session. Declare `kind = "interactive"` in `[check]` and
an interactor with `profile = "testlib"` in `[check.interactive]`. The required
`checking` setting chooses the authority:

- `interactor`: the interactor accepts, rejects or scores; no checker is allowed.
- `checker`: the interactor collects `tout`; the required `[check] checker`
  judges a private copy with its own `simple` or `testlib` profile.
- `interactor+checker`: the interactor must accept before the checker runs.

A configured validator runs first. Invalid input prevents the pair from
starting. Each judge gets private copies of input and answer; `answer = "none"`
supplies an empty answer file. The solution receives its configured arguments
and connected pipes, without the judge's private paths.

Relay mode is the default. Failed tests retain bounded dialogue transcripts
under the interactor run; the report describes any gaps or write failures.
Passing tests remove the transcript and extracted `tout`, keeping the judge
reports. Format 2 retains ordered events (`events.jsonl`), raw directional
bytes (`s_to_i.bin`, `i_to_s.bin`) and counters/digests (`meta.json`);
only complete, gap-free session traces qualify for playback.
`mode = "direct"` connects the children directly: counters are `null` and
the transcript is `unavailable`. A nonzero `idle_s` watchdog is allowed
only in relay mode and measures time without successful forwarding.

`interactor_allowance_s` extends the interactor's deadline beyond the
solution's; `peer_allowance_s` bounds how long either root may keep running
after its peer exits. `early_reader_close = true` permits normalising a
solution's SIGPIPE only after an accepting interactor exits. Otherwise that
signal is a runtime error.

Seeds are opt-in: `solution_seed = "env"` and the interactor's `seed = "env"`
set only that role's seed variable; an interactor wrapper may instead declare
`seed = "argv"` to receive its seed last. The report records each value and
marks undeclared seeds as `none`.

`cpf test --rerun <job>` runs the failed sessions of an earlier `cpf test`
job of the same problem again with their recorded seeds and says whether
each failure reproduced. `<job>` is a job id (`.cpforge/runs/<job>/`); its
`report.json` must be a finished job report of command `test` for this
problem whose tests were run by `cpf test` (also with `--rerun`); reports of
`cpf interactor-test` jobs are not eligible. A rerun refers to the named
report only and never follows that report's own `rerun` links.

An *eligible* entry is an entry of the original report's `tests[]` with a
`session` whose verdict is not `passed`, not a full score, and not
`cancelled`, `infrastructure` or `internal_policy_error` (those say nothing
about the solution or the judges). Without `--case`, every eligible entry
is rerun, in the original order, including tests disabled since. Each
`--case <id>` selects every eligible entry of that id, in the original
order; repeating an id in a rerun is a usage error (2). Each rerun entry's
test must still exist with the input and answer hashes that the original
entry recorded, and each role's seed declaration (`env`, `argv` or `none`)
must be the one its session recorded; the recorded values are then
supplied instead of fresh ones. Sources, roles, limits and `[check]` are
the current ones (rebuilt as for `cpf test`; the report's fingerprints show
what changed).

Each rerun test entry carries `rerun: {of_job, of_index, of_test,
reproduced}`: the original job, the index of the original entry in its
`tests[]`, the test id, and whether the new session verdict equals the
original session verdict. `reproduced` is `null` when no new session
verdict exists (the pair did not start, for example because the validator
now rejects the input, a build failed or the job was cancelled first). The
human output adds `reproduced`, `not reproduced (was <verdict>)` or `not
compared` to each test line. Reproduction does not change the status: it
is that of the rerun tests as for `cpf test` (1 for solution failures and
partial scores, 4 unchecked, 5 judge or validator failures, 10
infrastructure, cancellation as usual). A rerun publishes no run fact
(`fact` is `null`) and runs no `after_test` hook. It is not a determinism
promise: a reproduced verdict does not mean the dialogue was the same, and
a passing rerun does not prove a fix or equivalent timing.

`--rerun` conflicts with every `cpf test` subcommand (2); it accepts
`--case`, `--profile`, `--deadline`, `--json` and `--events` with their
usual rules. Refusals: 2 for a `<job>` outside the job id grammar; 7 when
the problem is not interactive or a role's seed declaration changed; 8 when
`.cpforge/runs/<job>/report.json` is missing, unreadable or not a valid job
report, when it is not an eligible report of this problem, when it has no
eligible entry, when a `--case` id selects no eligible entry, or when a
rerun test is missing, unhealthy or its input or answer hash differs (like
any unknown or unhealthy test). Windows refuses with 10 as for every
interactive test.

`--json` includes the `interactive_v7` session facts, decision, deadlines,
transport counters, seeds and transcript status. Status 0 means passed; 1
means a solution failure or partial score; 4 means unchecked; 5 means a judge
or validator failure; 10 means infrastructure failure. Build failure is 3,
configuration refusal is 7, and output delivery failure is 11. Cancellation
uses the normal job cancellation status. Windows refuses before admission
with status 10 and `unsupported platform: build/test/run/cmd execution
requires Linux or macOS`. Interactive stress also runs on these platforms.

# Interrupting jobs

This applies to `cpf build`, `cpf test`, `cpf interactor-test`, `cpf run`, `cpf cmd`, `cpf stress`,
`cpf submit-prep` in stage mode and the `on_switch` hooks of `cpf switch`,
on Linux and macOS.
Source-copy `submit-prep`, including `--copy`, is available on every OS.

- **First Ctrl-C (`SIGINT`) or `SIGTERM`**: the job is cancelled. Running
  programs, including `after_test` and `on_switch` hooks, are stopped with
  their process groups, and runs not yet started are reported as `cancelled`.
  The report is still saved, `--json` still prints it, and the summary is still
  shown on stderr. `cpf` then exits by the same signal (a shell shows 130 or
  143). If the output cannot be written, the status is 11 instead.
- **A second signal at least 100 ms after the first** forces exit: `cpf` kills
  every running program's process group and exits at once by that signal,
  without waiting for the report. Records already saved remain.
- **During planning** (reading configuration and selecting the problem), a
  signal refuses the job before it is created: nothing is written under
  `.cpforge/runs/` and `--json` prints a refusal of class `cancelled`.
- **After the report has been delivered**, a single signal no longer changes
  the result or the status; a second one still forces exit.
- `cpf switch` itself, and commands that only read (`current`, `status`,
  `config`, and similar), keep the default signal behaviour: they stop
  immediately. A selection that `cpf switch` already committed stays committed
  when its hooks are interrupted.
- `cpf search` and `cpf ls --archived` also listen for the first signal:
  they stop waiting for a slow filesystem, print what they have, and exit
  by the same signal.
- **Fetch interruption handling.** `cpf fetch` also
  listens for the first signal: it stops waiting for the network, prints what
  it has, and exits by the same signal.
  Source-copy `cpf submit-prep` does the same while it
  copies to the clipboard. A second signal forces exit.
- On Windows, Ctrl-C, Ctrl-Break and closing the console cancel the
  commands above that run there; the status is then 6.
- Programs that leave their process group (for example with `setsid`) are not
  stopped.

# Finding contests

```
cpf contests <site> [--upcoming] [--running] [--past] [--gym]
                    [-q|--query <q>] [--refresh] [--offline] [--switch|--no-switch] [--json]
```

List public contests from `codeforces` or `atcoder`, including outside a
workspace. `--gym` selects Codeforces public Gym contests instead of regular
contests; it is a usage error on another site. Other site tokens fail with
`unsupported{contest_list}`, exit 2, and the supported sites.

```sh
cpf contests codeforces --upcoming
cpf contests codeforces --gym -q 'title:training'
cpf contests atcoder --running --upcoming
cpf contests atcoder --past -q 'start:2026-01-01..2026-12-31'
cpf contests atcoder --offline --json
cpf contests codeforces --refresh --json
```

The plain table shows phase, local start (`YYYY-MM-DD HH:MM`), duration
(`H:MM`), native id and title. Unknown start/duration is `-`. Running contests
come first, followed by upcoming contests in start order, then ended contests
with the newest first. Missing starts follow known starts within their phase;
identity breaks ties. When stdin and stdout are terminals and `--json` is
absent, the full-screen contest picker opens instead. Redirected/piped output
and `--json` retain the table/document behavior. Without phase flags, every
phase known in the index is included;
multiple flags select their union. An empty filtered result succeeds.

`-q` uses the shared query language (words, quotes, parentheses, negation, OR,
and comma alternatives). Plain words fuzzy-match title and contest identity.
Contest fields are `phase:upcoming|running|ended`, `start:<date-range>`,
`title:<fuzzy-text>`, and `kind:contest|gym`. The pipes here describe allowed
values; use e.g. `phase:running,ended` for alternatives. `start:` has the same
local-day and range semantics as problem date filters. Unknown fields, invalid
values and syntax errors report a column and exit 2 outside the picker. In the
picker, errors show their column beside the query and keep the last valid rows.

The picker header shows the site, kind and index age (or `offline`). `-q`
initializes the live query. Up/Down, PageUp/PageDown and Home/End navigate;
Enter opens the selected contest's tasks. Unfetchable contests and upcoming
contests without tasks show a footer message and stay on the contest screen.
Esc exits without fetching. In list focus, `q` also exits and `r` refreshes the
current list; Ctrl-R refreshes in either focus.

Both screens start with **query focus**. Printable keys type into the query,
including `j`, `k`, spaces and any rebound printable key. Navigation keys still
move the list. **Tab switches query/list focus** (`focus` action): in list
focus, printable bindings act on the list; other text starts editing the query.
This gives the task screen Space/`a`/`n` shortcuts without stealing query input.
Esc returns from tasks with the contest query and cursor intact.

AtCoder loads one older archive page in the background when navigation reaches
the last ended row, displaying `loading older contests…`. No-hit searches show
`search older contests (Enter)`; Enter keeps loading pages until a hit appears
or an empty page ends the archive. Every successful page updates the same
index as `--past`. Only one listing/enumeration request runs at a time, using
the shared courtesy permits and request budget. Offline mode uses loaded rows
and never loads archive pages.

The task screen uses fetch's existing contest enumeration, cache and challenge
handling. All tasks start selected. With list focus, Space toggles the current
visible task, `a` selects all tasks and `n` selects none, including hidden rows.
The task query supports plain words over label/title, `label:` and `title:`,
plus the shared grouping, negation and OR syntax. Enter fetches selected tasks
in the current workspace: all selected omits `--only`; a subset supplies those
labels. No selection shows a message. Outside a workspace it shows
`open a workspace to fetch (cpf init)`. Progress and result lines stay on screen;
after completion any key exits with fetch's status. Esc or Ctrl-C cancels a
running fetch. A successful fetch switches to the first selected task when
`fetch.switch` is true or `--switch` was supplied; `--no-switch` overrides it.

Rebind these actions in user `[ui.keys.contests]` and `[ui.keys.tasks]` tables:
`move_up`, `move_down`, `page_up`, `page_down`, `first`, `last`, `open`, `back`,
`focus`, `toggle_value`, `select_all`, `select_none`, `refresh`, `quit` and
`interrupt`. Printable bindings run only with list focus. For example:

```toml
[ui.keys.contests]
"f5" = "refresh"
[ui.keys.tasks]
"ctrl-a" = "select_all"
"ctrl-n" = "select_none"
```

The long-lived index is `<user-cache>/contests/<site>-<kind>.json`. Its base is
`CPF_CACHE_DIR`, then user `http.cache_dir`, then the platform cache default
(the same base as the shared HTTP permit). It is separate from workspace HTTP
response bodies. Listing creates no workspace records. Refreshes merge by
identity: entries already ended in the index are retained permanently and
never replaced; other entries can change title, start, duration and phase.
There are no per-contest detail requests for ended entries.

`contests.refresh_hours` is a finite number ≥ 0 in user or workspace
configuration, default 6. The current list refreshes when never fetched or older
than that interval. Set `0` to refresh it only with `--refresh`, including when
no index exists yet. `--refresh` always requests the current list. `--offline`
(and `http.offline`) takes precedence and uses the index alone; an empty or
absent index is `offline_miss`, exit 12. A query matching nothing is not a miss.

For non-terminal AtCoder listings, `--past` also walks archive pages. It resumes the first unfinished
page, or rechecks page 1 on refresh and stops at the first page adding no new
identity. An empty page ends the archive. Progress is saved after every
successful page, so another invocation can continue after a budget or network
failure. Once the end is known, fresh-index calls avoid the archive; refresh
rechecks it. The shared request budget can require several invocations to
finish an initial archive scan.

Each index publication writes a temporary file and atomically renames it.
Concurrent commands need no index lock: readers see a whole file and the last
writer wins. A concurrent writer may supersede another command's additions;
a later refresh can rediscover them. `--json` emits the schema-1 `contests`
document (report contract §6.1), with UTC timestamps, canonical fetch URLs,
`fetchable`, source/cache information and query scores when the query has words.
Network, challenge, rate-limit and parser failures use the shared fetch outcome
table and exit codes. Earlier successful archive pages remain saved on failure.

# Fetching problems

`cpf fetch` downloads and safely refetches problems and samples.

```
cpf fetch <url> [--only <label>]... [--all-in-section] [--disable-removed] [--offline] [--create-on-failure] [--switch|--no-switch] [--json]
cpf fetch <problem> [--disable-removed] [--offline] [--create-on-failure] [--switch|--no-switch] [--json]
cpf fetch contest:<name> [--only <label>]... [--disable-removed] [--offline] [--create-on-failure] [--switch|--no-switch] [--json]
cpf fetch <problem-url-or-ref> --from-html <path-or-> [--disable-removed] [--offline] [--switch|--no-switch] [--json]
cpf fetch --history [<problem>]
```

Add `--switch` to any fetch that selects exactly one problem, including
`--from-html` and contest fetches with `--only A`. A successful creation or
refetch selects it through the same selection record, active link and
`on_switch` hooks as `cpf switch`. Explicit `--switch` with several selected
members is usage error 2 before any problem transaction; use `--only` to narrow
the selection. A failed fetch leaves the selection unchanged. A placeholder
created on failure is usable and **is selected**, while fetch keeps its partial
status. Existing placeholders on failed refetch are not selected.

Set `[fetch] switch = true` in user or workspace configuration to enable this
for single-member fetches by default. Bulk fetches with several selected members
keep their usual behavior with this default. `--no-switch` disables it for one
call; it conflicts with `--switch`. Neither flag is accepted with `--history`.
With `--json`, the fetch document remains the only stdout document.

`cpf fetch` creates or updates problems from AtCoder, CSES, Codeforces,
Kattis, yukicoder, DMOJ, laptrinhonline.club, MCPT, HUSC, Timus, POJ, HackerRank practice, HackerEarth practice, Algotester, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, acmp, USACO, QOJ, Universal Cup, UOJ, AOJ, LibreOJ, Luogu, Quera, Szkopuł, Baekjoon, SPOJ, Eolymp, oj.uz, TIOJ, NTUCPC, NTHU OJ, NZOI Training, Toph, MatCom Online Grader, CodeChef, ZeroJudge, Library Checker and Project Euler: their metadata (title, limits, kind, URL) and their
sample tests. Project Euler is answer-only, stored as `output_only`, with
zero samples and `no_samples`; it publishes no time or memory limits. It sends no
login or cookies and uses HTTPS `GET`, except POJ’s plain HTTP `GET` and LibreOJ’s read-only public
`POST`. It runs no program, so it works the same on Linux, macOS and Windows. The rules are in the sites
contract (requests, permit, cache, adapters) and storage contract §5.8
(what is written).

When automated fetching meets a challenge, open the problem in your browser and
choose **Save as… → Web page, HTML only**, then run:

```
cpf fetch https://www.spoj.com/problems/TEST/ --from-html saved.html
cpf fetch . --from-html saved.html
cat saved.html | cpf fetch cses:1068 --from-html -
```

The reference / `.` forms use an existing problem with a recorded URL.
New bare Jutge and MatCom identities use their default language or slug;
a URL can create a new problem. This manual path works for AtCoder, CSES,
Codeforces public/gym, Kattis, yukicoder, DMOJ, laptrinhonline.club, MCPT, HUSC, Timus, POJ, HackerRank practice, HackerEarth practice, Algotester, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, acmp, Project Euler,
USACO, Luogu, Quera, Baekjoon, SPOJ, TIOJ, NTUCPC, NTHU OJ, NZOI Training, Toph and MatCom Online Grader. Other parsers refuse with
`unsupported{from_html}`; recognised sites without a parser still report
`unsupported{no_parser}`. See [the adapter table](contracts/sites.md#831-saved-pages---from-html).
No HTTP cache, permit, cooldown or network is used, even without `--offline`.
Saved challenge/login pages still fail normally. Browser saving may change
markup; if required markup changes, parsing fails as `unrecognized`.

Supply one problem only; contest, section and bulk selections, unknown sites,
several targets, and `--create-on-failure` together with `--from-html` are usage
errors (2). Missing/unreadable files and directories are usage errors before
workspace writes. Files larger than the adapter cap (currently 8 MiB) fail
with `network{too_large_decoded}` (12). Charset and sample rules are the same
as online; acmp's Windows-1251 meta declaration works. Success publishes or
refetches normally, including filling a placeholder and preserving user tests.
Failure never offers or creates a placeholder. Reports mark `source: "file"`,
with no HTTP status or local path; human output says "parsed from saved page".
The terminal UI fetch form is unchanged.

Recognised (no parser yet): HackerRank contest challenges, HackerEarth challenge problems, CSAcademy,
Hacker Cup, Code Jam, Kick Start, HDU, VNOJ,
LightOJ, UVa and Live Archive, plus Codeforces EDU.
Their problem URLs resolve to ordinary identities (sites §8.26), but fetching
fails before HTTP as `unsupported: no_parser (cpf cannot read <site> pages yet)`,
including offline. A new problem is created as a placeholder after approval
with `--create-on-failure` or the terminal prompt (exit 9); otherwise exit 12
with a hint. Existing placeholders remain unchanged on `cpf fetch .` (exit 12).
Recognised contest/round/list URLs give `unsupported: contest_no_parser`
without requests, writes or prompts. Submit prints no URL for these identities.

Kattis contest problem URLs and one-label instance hosts also resolve to the
ordinary Kattis identity and fetch from `https://open.kattis.com/problems/<id>`.
Kattis contest lists give `contest_no_parser`; a task not public on open fails
`not_found` and is eligible for an approved placeholder.

**What is fetched.** `<url>` is resolved without a request (sites contract
§8.4, §8.5, §8.7–§8.21):

- an AtCoder task URL (`https://atcoder.jp/contests/<c>/tasks/<t>`) or a
  CSES task URL (`https://cses.fi/problemset/task/<n>`): that problem,
  stored as `problems/atcoder-<t>` (`atcoder:<t>`) or `problems/cses-<n>`
  in flat layout, `problems/atcoder/<t>` or `problems/cses/<n>` in site layout
  (`cses:<n>`);
- an AtCoder contest URL (`/contests/<c>` or `/contests/<c>/tasks`): every
  task of the contest, then the contest record
  `contests/atcoder-<c>/contest.toml` (flat) or
  `contests/atcoder/<c>/contest.toml` (site), which lists the members that are
  committed (storage contract §5.8.13);
- a CSES contest task URL (`https://cses.fi/<c>/task/<L>`): identity
  `cses:<c>-<l>` (lowercase label), key `cses-<c>-<l>`, stored as
  `problems/cses-<c>-<l>` (flat) or `problems/cses/<c>-<l>` (site).
  URL labels match `[A-Z][A-Z0-9]{0,3}` case-sensitively;
- a public numbered CSES contest (`https://cses.fi/<c>/list/` or `/<c>`,
  `<c>` matching `[1-9][0-9]{0,6}`): every selected task, then membership
  in `contests/cses-<c>/contest.toml` (flat) or
  `contests/cses/<c>/contest.toml` (site), identity `cses:<c>`, using the
  same contest machinery as AtCoder;
- a Codeforces problem (`https://codeforces.com/contest/<c>/problem/<L>`
  or `/problemset/problem/<c>/<L>`) or HTML gym problem
  (`https://codeforces.com/gym/<g>/problem/<L>`): identity
  `codeforces:<c>-<l>` or `codeforces:gym<g>-<l>`, with lowercase label;
  key `codeforces-<native>`, stored as `problems/<key>` (flat) or
  `problems/codeforces/<native>` (site). Problemset URLs are aliases;
  canonical requests use `/contest/<c>/problem/<L>`;
- a Codeforces contest (`https://codeforces.com/contest/<c>`) or gym
  (`https://codeforces.com/gym/<g>`): shared contest selection and `--only`,
  identity `codeforces:<c>` or `codeforces:gym<g>`, key
  `codeforces-<native>`, mapped `contests/<key>` or
  `contests/codeforces/<native>`;
- a Kattis problem (`https://open.kattis.com/problems/<id>`): identity
  `kattis:<id>`, key `kattis-<id>`, stored as `problems/<key>` (flat) or
  `problems/kattis/<id>` (site);
- a DMOJ problem (`https://dmoj.ca/problem/<code>`): identity `dmoj:<code>`,
  key `dmoj-<code>`, site path `problems/dmoj/<code>` (flat `problems/<key>`).
  Codes match `[a-z0-9]{1,20}` exactly. Samples come from statement headings
  followed by `pre` elements; interactive samples are skipped. No contests or
  bulk selection. Other hosts and paths, including PDF and submit pages, are
  refused before requests. Submit prints `https://dmoj.ca/problem/<code>/submit`.
  Coverage uses synthetic markup following DMOJ’s open-source templates; real-page
  cases are pending after Cloudflare challenges;
- an Algotester problem (`https://algotester.com/en/ArchiveProblem/DisplayWithFile/<n>`):
  identity `algotester:<n>`, key `algotester-<n>`, site path
  `problems/algotester/<n>` (flat `problems/algotester-<n>`). Natives match
  `[1-9][0-9]{0,6}`. `DisplayWithEditor` and optional two-letter language
  prefixes resolve to the same identity and one canonical `/en/` GET. The
  UTF-8 page supplies title, limits and ordered table samples. Shared
  challenge, cache/offline, budgets and 2 s/concurrency 1 rules apply.
  Login redirects give `auth_required`; language-prefixed contest and
  contest-problem forms remain `contest_no_parser` with zero requests.
  Saved HTML is supported. Submit displays the canonical problem URL,
  where the submit form lives. See sites §8.42.
- a HUSC problem (`https://coder.husc.edu.vn/problem/<code>`): token `husc`,
  identity `husc:<code>`, key `husc-<code>`, site path `problems/husc/<code>`
  (flat `problems/husc-<code>`). Codes match `[a-z0-9]{1,20}` exactly.
  HTTP upgrades to HTTPS; only the exact host is accepted. One UTF-8 page
  supplies the custom fl-theme title, Vietnamese/English limits and ordered
  samples. Decimal commas are accepted for time limits. PDF-only statements
  give `unsupported{statement_attachment}` after one request; PDFs are never
  requested. Contests and descendants give `unsupported{contest_no_parser}`;
  PDF, pdfdata, submit, list, user and API paths are refused before requests.
  DMOJ login, challenge, cache/offline, budgets and 2 s/concurrency 1 rules
  apply. Saved HTML is supported. Submit only displays
  `https://coder.husc.edu.vn/problem/<code>/submit`. See sites §8.41.
- an MCPT problem (`https://mcpt.ca/problem/<code>`): token `mcpt`, code
  `[a-z0-9]{1,32}` exactly, identity `mcpt:<code>`, key `mcpt-<code>`, site path
  `problems/mcpt/<code>` (flat `problems/mcpt-<code>`). HTTP and `www.mcpt.ca`
  input resolve to one apex HTTPS GET. The shared DMOJ fork profile takes the
  statement directly under `div#content-left`, ignoring comments, and tries
  DMOJ sample headings first. Contests and descendants give
  `unsupported{contest_no_parser}`; all other paths give `unsupported{url}`.
  Saved HTML is supported; empty-host canonical and `og:url` metadata are absent
  for identity checks. Shared cache/offline, budgets, fsck/status/layout and
  2 s/concurrency 1 rules apply. Submit only displays
  `https://mcpt.ca/problem/<code>/submit`. MCPT is excluded from unattended
  live smoke because its robots.txt asks AI crawlers not to fetch. See sites §8.50;
- a laptrinhonline.club problem (`https://laptrinhonline.club/problem/<code>`;
  `www.laptrinhonline.club` input resolves to the apex, which is the only host
  requested): identity `laptrinhonline:<code>`, key `laptrinhonline-<code>`,
  site path `problems/laptrinhonline/<code>` (flat `problems/<key>`). Codes match
  `[a-z0-9]{1,20}` exactly. It is a DMOJ instance sharing the DMOJ parser; the
  statement is the `div.content-description` directly under `div#content-left`
  (comments reuse the class and are ignored). Samples follow free-text labels
  (`Input`/`Output`, `Đầu vào`/`Đầu ra`, `Dữ liệu vào`/`ra`) after a `Ví dụ` or
  `Example` marker; unpairable labels keep the problem with zero samples and
  warn `samples_unparsed`. Contests give `unsupported{contest_no_parser}`; other
  paths are refused before requests. Submit prints
  `https://laptrinhonline.club/problem/<code>/submit`;
- a Jutge classic problem (`https://jutge.org/problems/P10047_en`): token
  `jutge`, native `P[0-9]{5}`, identity `jutge:P10047`, key `jutge-P10047`,
  site path `problems/jutge/P10047` (flat `problems/jutge-P10047`). HTTP and
  `www` input normalize to apex HTTPS. Languages `en`, `ca`, `es`, `fr`,
  `de`, `nl` share an identity; the canonical GET and stored URL keep the
  requested language. A new bare `jutge:P10047` reference defaults to `_en`;
  refetches use the recorded URL. Fetching another translation updates that
  URL without changing the identity. Both limits are unavailable without
  warnings. Horizontal public test cases are stored once; repeated vertical
  views are ignored. G and other letter families give `unsupported{kind}`;
  pdf/zip and other paths give `unsupported{url}`; competitions give
  `unsupported{contest_no_parser}`, all before requests. Saved HTML is
  supported. Courtesy is 2 s with concurrency 1, using shared cache/offline,
  budgets, fsck/status/layout. Submit displays the canonical problem URL.
  See sites §8.47.
- an Acepta el Reto problem (`https://aceptaelreto.com/problem/statement.php?id=<n>`;
  `www` and HTTP input normalize to apex HTTPS): `aceptaelreto:<n>`, key
  `aceptaelreto-<n>`, site path `problems/aceptaelreto/<n>` (flat
  `problems/aceptaelreto-<n>`). Natives match `[1-9][0-9]{2,5}`.
  Unrelated query parameters are ignored; missing/repeated `id` is refused.
  Static `/pub/problems/v001/00/st/statements/Spanish/index.html` resolves
  to problem 100. One HTML GET supplies batch metadata and one sample pair;
  decimal-comma limits and significant sample spaces are preserved.
  Volume/category pages give `unsupported{contest_no_parser}`; other paths
  give `unsupported{url}` without requests. Submit displays
  `https://aceptaelreto.com/problem/send.php?id=<n>`. Saved HTML is supported.
  See sites §8.37.
- an EOJ problem (`https://acm.ecnu.edu.cn/problem/<n>/`, exact host;
  HTTP input becomes HTTPS and the input slash is optional): `ecnu:<n>`,
  key `ecnu-<n>`, `problems/ecnu/<n>` (flat `problems/ecnu-<n>`), native
  `[1-9][0-9]{0,5}`. One UTF-8 HTML GET with the canonical trailing slash;
  scoped title/limits and ordered example samples, standard I/O, exact
  `interactive` tag skips samples. Saved HTML is supported. List/slug paths
  give `unsupported{url}`; contests give `unsupported{contest_no_parser}`
  before HTTP. Submit displays `/problem/<n>/submit/` only. See sites §8.38.
- a KOI Study problem (`https://koistudy.net/prob_page?NO=<n>`): identity
  `koistudy:<n>`, key `koistudy-<n>`, site path `problems/koistudy/<n>`
  (flat `problems/koistudy-<n>`). Native ids match `[1-9][0-9]{0,6}`;
  HTTP and `www` input normalize to apex HTTPS, with exactly one `NO`
  parameter. One UTF-8 HTML GET reads `script#prob-data` JSON and pairs
  Korean `입력`/`출력` sample blocks, ignoring `설명`. HTTP 403 and login
  redirects give `auth_required`; short missing-problem notices give
  `not_found`. No contest/list parser. Submit displays the canonical URL.
  Saved HTML is supported. See sites §8.46.
- a Dotcpp problem (`https://www.dotcpp.com/oj/problem<n>.html`; apex input
  normalizes to `www`): `dotcpp:<n>`, key `dotcpp-<n>`, site path
  `problems/dotcpp/<n>` (flat `problems/dotcpp-<n>`). Native ids are
  `[1-9][0-9]{3,5}`. Contest pages have no parser; all other paths are refused
  before HTTP. Requests are HTTPS without queries; saved HTML is supported.
  Submit support is omitted because no form has been established.
- an infoarena problem (`https://infoarena.ro/problema/<slug>`; `www` input
  normalizes to the apex): `infoarena:<slug>`, key `infoarena-<slug>`, site
  path `problems/infoarena/<slug>` (flat `problems/infoarena-<slug>`).
  Slugs match `[a-z0-9][a-z0-9_-]{0,53}`. HTTP input becomes HTTPS; one
  trailing slash, query and fragment are ignored. One HTML GET supplies
  batch metadata and example-table rows. Validated file names are recorded
  as `[config] io` on creation with `file_io_recorded`; `stdin, stdout`
  leaves that override absent. Invalid names give `unsupported{file_io}`.
  The wiki's same-problem `?action=edit` redirect gives `not_found` after
  one exchange. `/concursuri…` and `/runda/…` give `contest_no_parser`;
  archive and other paths give `unsupported{url}`, without requests.
  Submit displays the problem URL. Saved HTML is supported. See sites §8.36.
- a POJ problem (`http://poj.org/problem?id=<n>`; `www.poj.org` input resolves
  to `poj.org`): `poj:<n>`, key `poj-<n>`, `problems/poj/<n>`, numbers
  1000–99999. Fetched over plain HTTP: pages travel unencrypted and can be read
  or altered in transit. They are untrusted input like every response; no
  scraped value becomes a judging setting, so the exposure is the page content
  itself. Case Time Limit overrides Time Limit, K means 1024 bytes, special
  judges produce an answer hint and kind stays batch. Unpairable sample
  headings retain the problem with zero samples and warnings. No contests or
  bulk; `cid` is `unsupported{contest_no_parser}`. Submit displays
  `http://poj.org/submit?problem_id=<n>` only. See sites §8.32.
- a HackerRank practice challenge (`https://www.hackerrank.com/challenges/<slug>/problem`):
  identity `hackerrank:<slug>`, key `hackerrank-<slug>`, site path
  `problems/hackerrank/<slug>`. Bare host, optional `/problem`, and
  `/contests/master/challenges/<slug>` aliases retain the same canonical URL.
  One canonical UTF-8 GET reads percent-encoded `initialData`, with HTML sample
  blocks in `body_html`. Annotated STDIN/Function inputs use the STDIN column;
  assignment-only inputs publish zero samples with `samples_unparsed` and
  `no_samples`. Time and memory limits are unavailable without warnings.
  Saved HTML is supported; submit displays the canonical problem URL.
  Other contest challenges retain `unsupported{no_parser}`. See sites §8.48.
- a HackerEarth practice problem (`https://www.hackerearth.com/problem/<k>/<slug>/`
  or `/practice/<…>/practice-problems/<k>/<slug>/`, where `k` is `algorithm`
  or `approximate`): identity `hackerearth:<slug>`, key `hackerearth-<slug>`,
  site path `problems/hackerearth/<slug>` (flat `problems/hackerearth-<slug>`).
  The legacy canonical URL is fetched once logically, following its 307 to
  the current practice path and recording that final URL in provenance.
  A redirect to `/practice/` or HTTP 404 is `not_found`; login targets are
  refused before following. HTML supplies title, time/memory chips and paired
  Examples boxes; `--from-html` is supported. Approximate problems are batch
  with `multiple_answers_hint`; English interactive statements skip samples.
  Challenge identities `<contest>.<slug>` remain `unsupported{no_parser}`,
  and contest forms remain `contest_no_parser`. Submit displays the canonical
  problem URL only. See sites §8.44.
- a Timus archive problem (`https://acm.timus.ru/problem.aspx?space=1&num=<n>`):
  identity `timus:<n>`, key `timus-<n>`, site path `problems/timus/<n>`
  (flat `problems/<key>`), where `<n>` matches `[1-9][0-9]{3}`.
  Identity comes from the query: parameter order is free, `space=1` may be
  omitted, and `locale` is ignored. Other or repeated parameters, other paths
  and hosts (including `timus.online`) are unsupported with zero requests.
  The canonical request retains `?space=1&num=<n>` without `locale`, so statements
  are English; cache keys and provenance keep this query. No contests or bulk.
  Samples come from statement tables; interactive samples are skipped.
  Submit prints `https://acm.timus.ru/submit.aspx?space=1&num=<n>`;
- a Project Euler problem (`https://projecteuler.net/problem=<n>`):
  identity `projecteuler:<n>`, key `projecteuler-<n>`, site path
  `problems/projecteuler/<n>`, where `<n>` matches `[1-9][0-9]{0,3}`.
  Only that exact path form on `projecteuler.net` is supported; archives,
  minimal pages, resources/data files, news and recent pages send zero requests.
  Fetch reads the title, statement and matching problem-number heading; it
  never downloads images or linked files. The canonical URL is also the
  submit URL. `401`, `403`, Security Verification and Cloudflare pages are
  challenges with persisted cooldowns; `/sign_in` redirects require login.
  Coverage is synthetic because real pages returned the site's bot check;
- a QOJ problem (`https://qoj.ac/problem/<n>`): identity `qoj:<n>`, key
  `qoj-<n>`, site path `problems/qoj/<n>`, where `<n>` is 1–7 decimal digits
  without a leading zero. Metadata comes from HTML; samples come from the
  attachments ZIP and preserve their exact bytes. PDF statements are never
  requested or parsed, and no other attachment contents are used or written.
  Require one distinct answer field suffix. A badge inside `div.uoj-content`
  whose collapsed text is exactly `Interactive` (case-sensitive) means
  interactive: empty samples, `interactive_samples_skipped`, no attachments
  request and no `no_samples` warning. Otherwise batch. This rule is QOJ-only.
  Multi-file submissions, contests and bulk selection are unsupported. QOJ
  contest dashboards require login; use Universal Cup URLs for public dashboards.
  Archives are capped at 32 MiB, each sample file at 8 MiB and all selected
  files at 64 MiB; size refusals direct you to `cpf test add`. Submit prints
  the canonical problem URL;
- a Universal Cup problem
  (`https://contest.ucup.ac/contest/<c>/problem/<p>`) or public contest
  (`https://contest.ucup.ac/contest/<c>`): problem identity `ucup:<p>`, key
  `ucup-<p>`, site path `problems/ucup/<p>`; contest identity `ucup:<c>`, key
  `ucup-<c>`, site path `contests/ucup/<c>`. Both numbers match
  `[1-9][0-9]{0,6}`. Problem metadata, submission fields, raw ZIP samples
  and size caps follow QOJ. The attachment request retains `contest_id=<c>`
  and accepts a direct ZIP or one restricted cached-download redirect.
  Public dashboards supply labels and same-contest problem links; shared
  contest membership, `--only`, 50-member bound, budgets, refetch and offline
  rules apply. Fetching the same problem through another contest updates its
  URL without changing its identity. Submit prints that stored problem URL.
  Login redirects require authentication; contests not started are unavailable.
  All other paths are unsupported with zero requests;
- a USACO contest problem
  (`https://usaco.org/index.php?page=viewproblem2&cpid=<n>`): identity
  `usaco:<n>`, key `usaco-<n>`, site path `problems/usaco/<n>`, where
  `<n>` is 1–6 decimal digits without a leading zero. Both query parameters
  are required in either order; extras, results and training URLs are refused
  before requests. One page supplies samples and its input/output file names
  (or standard streams). Valid file names are recorded under `[config] io`
  on creation; invalid names give `unsupported{file_io}`. Refetch warns on
  differences and preserves config. Limits are unavailable without warnings
  unless the statement explicitly gives a time limit. No contests, bulk
  selection or submit URL; 2 s courtesy spacing.
- a UOJ problem (`https://uoj.ac/problem/<n>`): identity `uoj:<n>`, key
  `uoj-<n>`, site path `problems/uoj/<n>`, where `<n>` is 1–7 decimal digits
  without a leading zero. Metadata comes from the title and statement's exact
  Chinese prose limit forms. Samples come from the 样例数据下载 link, as a
  direct ZIP or one restricted cached-download redirect, preserving raw bytes.
  ZIP selection and size caps are the same as QOJ. PDF statements and the
  separate attachment button are never requested. Multi-file submissions,
  contests and bulk selection are unsupported; submit prints the problem URL;
- a NTHU OJ problem (`https://acm.cs.nthu.edu.tw/problem/<n>/`, exact host):
  identity `nthu:<n>`, key `nthu-<n>`, site path `problems/nthu/<n>`
  (flat `problems/nthu-<n>`), native `[1-9][0-9]{0,5}`. HTTP input
  becomes HTTPS; the input slash is optional. One UTF-8 HTML GET, case-limit
  maxima and one textarea sample pair, standard I/O. Partial Judge Code/Header
  means `unsupported{kind}` before samples or publication. Contests give
  `unsupported{contest_no_parser}`; partial-code paths, lists and other paths
  give `unsupported{url}`. Saved HTML is supported. Submit only displays
  `https://acm.cs.nthu.edu.tw/users/submit/<n>`. See sites §8.39.
- an NTUCPC problem (`https://oj.ntucpc.org/problems/<n>` or
  `/contests/<c>/problems/<n>` on that host): global identity `ntucpc:<n>`,
  canonical URL and single GET `/problems/<n>`, shared TIOJ parsing. A contest
  (`https://oj.ntucpc.org/contests/<c>`) enumerates its Tasks panel once and
  uses the shared `--only`, 50-member bound and offline/refetch rules.
  Numbers match `[1-9][0-9]{0,5}`; keys are `ntucpc-<n>` / `ntucpc-<c>` and
  site paths `problems/ntucpc/<n>` / `contests/ntucpc/<c>`.
- a TIOJ problem (`https://tioj.ck.tp.edu.tw/problems/<n>`): identity
  `tioj:<n>`, maximum time and memory over subtask rows, numbered HTML sample
  panels. Literal sample prose is retained. Contest URLs remain unsupported.
- a Toph problem (`https://toph.co/p/<slug>`): identity `toph:<slug>`, key
  `toph-<slug>`, `problems/toph/<slug>`. Slugs are lowercase alphanumeric
  components separated by single hyphens, at most 59 bytes. HTTP, `www`,
  one trailing slash and the `.html` view normalize to the canonical apex
  HTTPS problem URL; `statement` language queries are ignored. One GET reads
  the server-rendered page, KaTeX TeX hint text, limit chips and sample pairs.
  `/c/<slug>` and `/problems/contests/<slug>` enumerate the latter URL once;
  labelled tasks support shared `--only`, the 50-member bound, budgets,
  refetch and offline cache. A next-page link fails before publication.
  Other paths, including robots-disallowed paths, send nothing. Saved HTML
  is supported; submit displays the canonical problem URL. Toph is excluded
  from unattended live smoke because its robots.txt asks AI crawlers not to
  fetch. See sites §8.49.
- a MatCom Online Grader problem
  (`https://matcomgrader.com/problem/<id>/<slug>/`): identity `matcom:<id>`,
  key `matcom-<id>`, `problems/matcom/<id>` (flat `problems/matcom-<id>`).
  IDs match `[1-9][0-9]{0,6}`; slugs match `[a-z0-9]+(-[a-z0-9]+)*`.
  HTTP and input `www.matcomgrader.com` normalize to apex HTTPS. The slug
  remains in the canonical URL and GET, stored for identity/key refetches;
  changing it updates metadata for the same problem. `/problem/<id>/` and
  a new bare `matcom:<id>` use the slug `problem`. Contest problems,
  overview and standing URLs (`/contest/<view>/<cid>`) select the single
  `/contest/problems/<cid>` GET, with labels in table order and the shared
  `--only`/50-member rules. Limits prefer g++; empty old tooltips leave
  both limits unavailable without warnings. MathJax TeX supplies hint text;
  sample `span.text` preserves exact bytes. Saved HTML is supported. Submit
  displays `https://matcomgrader.com/submit/<id>/`. Other paths send nothing.
  MatCom is excluded from unattended live smoke because robots.txt asks AI
  crawlers not to fetch. See sites §8.51.
- an NZOI Training problem (`https://train.nzoi.org.nz/problems/<n>`): identity
  `nzoi:<n>`, key `nzoi-<n>`, `problems/nzoi/<n>`, numbers `[1-9][0-9]{0,5}`.
  The title comes from the page heading; time (`<decimal> seconds`) and memory
  (`<int> megabytes`, 2^20 bytes each) come from the header lines. Samples are
  the numbered `Sample Input`/`Sample Output` highlighted blocks of the sample
  list; statement `Sample` headings and code blocks are prose. Input or output
  other than standard streams is `unsupported{file_io}`. Contest URLs
  (`/contests/<c>`) are `unsupported{contest_no_parser}`; submit, files and
  other paths are refused before any request. Submit prints
  `https://train.nzoi.org.nz/problems/<n>/submit` only. See sites §8.35.
- a CodeChef problem (`https://www.codechef.com/problems/<CODE>` or
  `/<CONTEST>/problems/<CODE>`): identity `codechef:<CODE>`, upper-case code;
  fetches only `https://www.codechef.com/api/contests/PRACTICE/problems/<CODE>`.
  The stored URL remains the canonical `/problems/<CODE>` page. Memory is
  unpublished; deleted samples are ignored. Missing or invalid sample data
  keeps the problem with `samples_unparsed` and `no_samples`.
- an Informatics problem (`https://informatics.msk.ru/mod/statements/view.php?chapterid=<n>`
  or `view3.php?chapterid=<n>`, extra `id` ignored): identity `informatics:<n>`,
  `[1-9][0-9]{0,6}`; one logical GET of `/py/problem/<n>/json`, with API
  provenance/cache key and the canonical `view.php?chapterid=<n>` stored URL.
  Title, optional limits and HTML samples come from JSON; absent limits have no
  warning. Output-only tasks need no samples; otherwise batch, standard I/O.
  Courtesy spacing is 10 s, concurrency 1. No contests or `--from-html` support
  (`unsupported{from_html}`); the Moodle shell has no statement. Submit displays
  the canonical problem URL. See sites §8.43.
- a ZeroJudge problem (`https://zerojudge.tw/ShowProblem?problemid=<id>`):
  identity `zerojudge:<id>`, lower-case id; fetches
  `https://zerojudge.tw/ShowProblem.api?problemid=<id>`. The stored URL remains
  `/ShowProblem?problemid=<id>`. Tolerant and Strict modes are batch; other
  judge modes are unsupported. Samples normalize CRLF/CR to LF and append a
  final LF when needed, preserving empty samples. CodeChef, TIOJ and NTUCPC use the
  same sample normalization; all three accept at most 64 pairs.
- an acmp problem (`https://acmp.ru/index.asp?main=task&id_task=<n>`;
  `www.acmp.ru` and the `/?main=task&id_task=<n>` alias normalize to the
  canonical URL): strict Windows-1251 or UTF-8 HTML, Russian metadata and
  numbered table samples, batch tasks, no contest parser;
- a SPOJ problem (`https://www.spoj.com/problems/<CODE>/`; bare `spoj.com`
  normalizes to `www.`): codes match `[A-Z0-9_]{1,8}` exactly. Identity
  `spoj:<CODE>`, key `spoj-<CODE>`, site path `problems/spoj/<CODE>`.
  One page supplies title, seconds (including ranges) and MB limits, and either
  labeled sections in one `pre` or paired `pre` blocks after an example heading.
  Inner whitespace is preserved. Unrecognized sample formats keep the problem
  with `no_samples` and `samples_unparsed`; interactive problems skip samples.
  Other paths, lowercase codes, contests and category lists cost zero requests.
  No bulk selection; 2 s courtesy spacing. Submit prints
  `https://www.spoj.com/submit/<CODE>/`. Fixtures are synthetic; real cases are
  pending because Cloudflare blocked collection;
- a Baekjoon problem (`https://acmicpc.net/problem/<n>`; `www.acmicpc.net`
  normalizes to the bare host): identity `boj:<n>`, key `boj-<n>`, site path
  `problems/boj/<n>`. Numbers match `[1-9][0-9]{0,5}`. One HTML page supplies
  title, limits by Korean header text, and contiguous numbered sample pairs.
  SPJ warns `multiple_answers_hint`; interactive skips samples with a warning;
  function and output-only labels are unsupported. All other paths, including
  status, submit, search and contests, make zero requests. No bulk selection;
  2 s courtesy spacing. Submit prints `https://acmicpc.net/submit/<n>`;
- a Szkopuł problem (`https://szkopul.edu.pl/problemset/problem/<key>/site/`,
  optionally `?key=statement`): identity `szkopul:<key>`, key `szkopul-<key>`,
  site path `problems/szkopul/<key>`. Keys match `[A-Za-z0-9_-]{1,32}` and
  preserve case. The canonical URL includes `?key=statement`. Polish HTML
  supplies label-based samples and memory limits; English is requested only
  after a Polish PDF. English fallback warns `statement_language{en}`.
  Both versions PDF records a batch problem without samples, with
  `statement_pdf` and `no_samples`. Attachments/PDFs are never requested or
  parsed; unpublished limits remain unavailable without warnings. Malformed
  sample labels warn `samples_unparsed` and keep the problem without samples.
  Fixed pl/en request headers have separate offline cache entries. No submit
  URL, contests or bulk selection. Other paths (including `/statement/`),
  submissions and submit queries are unsupported with zero requests;
- an oj.uz problem (`https://oj.uz/problem/view/<ID>`; `www.oj.uz`
  normalizes to the bare host): identity `ojuz:<ID>`, key `ojuz-<ID>`, site
  path `problems/ojuz/<ID>`. IDs are case-sensitive `[A-Za-z0-9_]{1,64}`;
  existing case-folded key collision checks apply. Queries such as `locale`
  are ignored. Title and limits come from the page; Batch and Output only
  map to `batch` and `output_only`, other labels refuse `unsupported{kind}`.
  PDFs are never requested or parsed. The first ZIP in the Attachments table
  is downloaded from `static.oj.uz` and saved unchanged as `attachments.zip`,
  with no build, grader or `[check]` configuration. Plain `.in`/`.out` or
  `.ans` pairs supply normalized samples in natural stem order. Grader,
  header, stub or manager entries warn `grader_task` with no samples.
  Missing/invalid archives warn `attachment_unavailable` but keep the page
  metadata. User-edited assets are kept with `attachment_kept_edited`.
  One or two requests, separate 2 s host permits, shared cache and budget.
  Lists, sources, submissions, submit/statistics pages and contests are
  unsupported with zero requests. Submit URL: `https://oj.uz/problem/submit/<ID>`;
- an Eolymp problem (`https://eolymp.com/problems/<n>` or
  `https://eolymp.com/<ll>/problems/<n>`, where `<ll>` is two lowercase
  letters; `www.eolymp.com` and `basecamp.eolymp.com` normalize to the bare
  host): identity `eolymp:<n>`, key `eolymp-<n>`, site path
  `problems/eolymp/<n>`. Numbers are 1–9999999 without leading zeroes.
  Query and fragment are ignored, and a trailing slash is optional. Request
  and submit URL are both `https://eolymp.com/problems/<n>`. One page's
  Next.js Flight JSON supplies the title, maximum CPU milliseconds and
  maximum memory bytes; only PROGRAM problems are supported, as batch.
  Each example downloads its input then output from `eolympusercontent.com`,
  retaining exact raw bytes as Library Checker does. Zero examples are valid;
  at most 20 examples cost `1 + 2k` requests, sharing the cache and budget.
  No checker or answer hints are inferred. Both hosts use 2 s courtesy.
  `/compete/...`, login, lists, users and other paths are unsupported with
  zero requests. There is no contest or bulk selection. Fixtures are synthetic.
- a Quera problem (`https://quera.org/problemset/<pk>`; `www.quera.org`
  and HTTP normalize to the HTTPS apex): identity `quera:<pk>`, key
  `quera-<pk>`, site path `problems/quera/<pk>`. IDs match
  `[1-9][0-9]{0,8}`. One Next.js page supplies Markdown limits and fenced
  samples; Persian and Arabic-Indic digits are accepted in numbers.
  Zip-only project tasks return `unsupported{kind}`; contest assignments
  return `unsupported{contest_no_parser}`. Saved HTML is supported.
  Submit displays the canonical problem URL. Courtesy spacing 2 s,
  concurrency 1; accounts redirects return `auth_required`.
- a Luogu problem (`https://www.luogu.com.cn/problem/<pid>`; bare
  `luogu.com.cn` normalizes to `www.`): identity `luogu:<pid>`, key
  `luogu-<pid>`, site path `problems/luogu/<pid>`. IDs match
  `[A-Z][A-Za-z0-9_]{1,31}` and preserve case; mirrored `CF1A` and
  `AT_abc300_a` remain Luogu problems. One page's embedded JSON supplies
  ordered exact sample strings and per-test limit maxima (ms, KB × 1024).
  Kind is batch because the page has no reliable interactive marker.
  Chinese/English tolerance and multiple-answer hints only warn. Record,
  recordnew, paste, contests and bulk fetch are unsupported with zero
  requests. Shared 2 s courtesy, body caps and offline caching apply.
  Submit prints `https://www.luogu.com.cn/problem/<pid>#submit`;
- a LibreOJ problem (`https://loj.ac/p/<n>` or `/problem/<n>`): identity
  `loj:<n>`, key `loj-<n>`, site path `problems/loj/<n>`. Numbers are 1–7
  decimal digits without a leading zero. One read-only public JSON POST to
  `api.loj.ac` supplies metadata and ordered samples; sample strings retain
  their bytes with only the final-LF rule. Interactive samples are skipped;
  submit-answer kinds, contests and bulk fetch are unsupported. Submit prints
  `https://loj.ac/p/<n>/submit`. The request body is part of the offline cache key;
- an AOJ problem (`https://onlinejudge.u-aizu.ac.jp/problems/<id>`): identity
  `aoj:<id>`, key `aoj-<id>`, site path `problems/aoj/<id>`. IDs match
  `[0-9A-Za-z][0-9A-Za-z_]{0,31}`, retaining case and leading zeroes.
  Course and challenge source/search URLs use the last path component;
  legacy `judge.u-aizu.ac.jp/onlinejudge/description.jsp?id=<id>` also works.
  Two public JSON APIs provide English metadata and exact sample bytes.
  Interactive statements skip the samples request. No contests or bulk fetch;
- a Library Checker problem (`https://judge.yosupo.jp/problem/<name>`):
  identity `librarychecker:<name>`, key `librarychecker-<name>`, site path
  `problems/librarychecker/<name>`. Names are lowercase letters, digits and
  underscores, start with a letter or digit, and contain at most 48 bytes.
  No contests, bulk fetch or submit URL. The official REST API and public
  bucket supply metadata, exact integrity-checked samples and `checker.cpp`.
  The checker shares the sample transaction; refetch replaces owned bytes
  and keeps user edits with `checker_kept_edited`. Missing or invalid checker
  sources warn `checker_unavailable` and still commit samples.
  Fetch never writes `[check]`: it prints the snippet below to paste and
  reports `checker = "checker.cpp"` in JSON. Supply `testlib.h` yourself;

- a yukicoder problem (`https://yukicoder.me/problems/no/<n>`) or contest
  (`https://yukicoder.me/contests/<c>`): identity `yukicoder:<native>`, key
  `yukicoder-<native>`, mapped `problems/yukicoder/<n>` or
  `contests/yukicoder/<c>` in site layout, `problems/<key>` or
  `contests/<key>` in flat layout. Problem numbers match `[1-9][0-9]{0,6}`,
  contest numbers `[1-9][0-9]{0,5}`. Contests use shared selection and
  `--only` with the unchanged 50-member bound. Statements are mostly
  Japanese, with no language setting. Internal problem ids, submit paths,
  lists, submissions, users, wiki and API URLs are unsupported (0 requests).
  The submit stage prints `https://yukicoder.me/problems/no/<n>/submit`;
- a CSES problemset task URL with `--all-in-section`: every task of its problemset
  section, without a contest record.

`http` URLs are normalized to HTTPS (POJ canonical URLs use HTTP); trailing `/`, query and fragment are
dropped, except for the identity queries of recognised sites (sites §8.26),
Timus, POJ, Acepta el Reto, USACO, Informatics and Szkopuł: validate them first
and keep canonical `?space=1&num=<n>`, `?page=viewproblem2&cpid=<n>`
or Szkopuł's `/site/?key=statement`; Informatics keeps `?chapterid=<n>`
in its stored problem URL and fetches its JSON API
(§8.12, §8.18 and §8.20 of the sites contract). USACO requires the exact `/index.php` path. CSES `/problemset/view/<n>` URLs also select a task. Collections
(`/boi/...`, `/ceoi/...`, `/dt/...`, `/contests`, `/courses`) are unsupported
(12): open one of their numbered contests instead, e.g.
`https://cses.fi/<c>/list/`. Text, scores, messages and stats pages are
unsupported with zero requests. Login-only contests are not supported
(`auth_required`); a not-started document without known markers is
`unrecognized`. A problemset list URL without a section task is unsupported
(12). CSES statements are taken as served; there is no language setting.

Kattis supports only `https://open.kattis.com/problems/<id>` with a lowercase
alphanumeric id of 1–56 characters. Identity `kattis:<id>`, key `kattis-<id>`,
site location `problems/kattis/<id>`; limits and samples come from statement
HTML. Other Kattis instances, contests, bulk selections, statistics, lists
and file URLs are unsupported. Samples ZIPs are never requested. The submit
stage prints no URL for Kattis.

Codeforces is best-effort public HTML only, with no cookies or API. Its host
is exactly `codeforces.com`; www/mobile/mirror hosts are unsupported.
Contest numbers match `[1-9][0-9]{0,5}`, gym numbers `[1-9][0-9]{5,6}`,
and URL labels `[A-Z][A-Z0-9]{0,3}` case-sensitively (for example `G1`).
Lists, standings, blog, profile, edu, group and acm pages are unsupported
with zero requests. A redirect to the root is `not_found`; `/enter…` is
`auth_required`. Gym attachment-only statements are
`unsupported{statement_attachment}`: “the statement is only an attachment;
add the tests manually (cpf test add)”. Attachments of every format are
never requested, downloaded or parsed. Standard stream values (`standard input`,
`stdin`, `standard output`, `stdout`) stay standard; other values are file
names, validated using the config rules and recorded on creation under
`[config] io`. Invalid or colliding names give `unsupported{file_io}`.
Refetch warns on differences and keeps config unchanged. For challenges or unavailable public HTML, use `cpf test add` as the
manual fallback.

A problem reference (`atcoder:abc300_a`, `cses-1068`, `codeforces:1950-a`, `.`, a
`<contest>/<label>` form) or `contest:<name>` fetches again from the URL
recorded in that problem's or contest's record. A local problem, or one
without a recorded URL, cannot be fetched (8).

A contest or section costs one logical listing request, then one logical
request per member. Redirects and retries can add wire requests; offline
fetching reads these pages from the cache. `--only <label>` (repeatable)
keeps only those members: exact contest labels, or task numbers for a CSES
section. Members stay in listing order; repeated labels select once.
`--only` requires a contest or section; `--all-in-section` requires a CSES
problemset task URL. At most 50 members may be selected; a larger selection or a
label that is not in the listing is
refused after the listing and before any member request, with nothing
written (2).

**Updates never lose your edits.** Each problem is one transaction
(storage contract §5.8.4). Test files are never modified or deleted: a
changed sample is published as new files (`sample-1.r2.in`, …) and the
catalog is updated to name them. For each sample (storage contract
§5.8.5):

- new upstream ordinal beyond any seen before: added and registered;
- changed upstream, not edited by you: the entry moves to the new files;
  the old files stay, shown as superseded by `cpf status`;
- edited by you: kept as it is; if upstream changed too, the upstream
  version is stored next to it as an unregistered pair, which
  `cpf test register` can adopt, and a warning names both the sample and
  the upstream copy (status 0);
- removed upstream: reported; `--disable-removed` disables its entry;
- removed by you from `tests.toml`: not added back.

Matching uses the pair's ordinal and recorded input and answer hashes.
Either file changed or missing counts as an edited pair. Updated entries
keep their id and enabled state. Custom tests do not take part in matching.

When the upstream samples cannot be matched to yours without guessing
(renumbered, duplicated), or a record or test file changed since the fetch
began, nothing is registered and `problem.toml` and the catalog stay
unchanged. The conflict is reported (status 9); fetch status and history
may still be written. A change detected only while the catalog is being
committed can leave the sample files already published as
unregistered downloads, listed in the fetch history (storage contract
§5.8.4 step 5, §5.8.8); your files and catalog are never changed by it.
Metadata is applied field by field: a field you edited that also changed
upstream is kept, and reported (status 9). Zero samples on a recognized
page are a warning, not a failure; existing tests stay and
`--disable-removed` is ignored. Interactive pages record the kind and skip
samples with a warning; judging them refuses before admission (7).

**Network.** Every request to a host goes through one per-user permit
shared by all cpf processes: at most one request at a time, 2 s apart for
AtCoder, Codeforces, Kattis, yukicoder, DMOJ, laptrinhonline.club, MCPT, HUSC, Timus, POJ, HackerRank practice, HackerEarth practice, Algotester, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, acmp, USACO, Luogu, Quera, Szkopuł, Baekjoon, SPOJ, TIOJ, NTUCPC, NTHU OJ, NZOI Training, Toph, MatCom Online Grader, CodeChef, ZeroJudge, LibreOJ, QOJ, Universal Cup, UOJ, each Eolymp wire host, each oj.uz wire host, each AOJ wire host and each Library Checker wire host, 1 s for CSES and 5 s for Project Euler. `Retry-After`
and cooldowns are persisted before the next request (sites contract §4, §5). One invocation sends at most 200
requests within 15 minutes (§3.4). The permit lives in the user cache
directory (`CPF_CACHE_DIR`, else `http.cache_dir` in the user
configuration, else the OS cache directory); a network filesystem there is
refused (§4.4). Pages are cached in `.cpforge/cache/http/` and revalidated
on every online fetch. `--offline` (or `http.offline = true`) sends no
request and reads only the cache; it may create problems (§6).

For transport diagnostics, set `CPF_HTTP_LOG` to a writable file path. Normal
builds append one JSON line per wire request, including redirects, retries
and conditional requests. Each record contains `time` (Unix milliseconds at
send), `host`, `path` (without query), `status` (null if no response headers
arrived), `wire_bytes` (encoded response-body bytes received before decoding,
excluding HTTP headers and framing), `connection_attempts`, `hop` and `retry`
(zero-based redirect and retry counts in the logical request). Connection
failures before a request is sent do not add lines; their attempts are carried
into the next wire record of the logical request, if any. The fetch JSON's
network totals also cover invocations with no wire requests. Discarded
redirect bodies have zero received body bytes. No bodies, samples, query
strings, headers or proxy URLs are logged. An open or append failure is
`network: http_log`; an open failure sends nothing. Appending happens after
the permit outcome has been persisted and the lock released, so logging never
interrupts the header/cooldown write sequence. Offline fetches add no records.
Use a separate log for each diagnostic run; the file is append-only and is
not rotated or truncated by cpf. The advisory live smoke uses a fresh log and
checks its line count against the fetch JSON totals.

**Output.** On stderr, one line per problem with its outcome
(`committed`, `unchanged`, `conflict`, `refused`, `failed`, or `cancelled`) and findings,
then warnings (such as `no_samples`, `language_fallback`,
`tolerance_hint`: hints are never applied). `--json` writes the `fetch`
document with `selection`, `problems`, `network` and `cancelled` fields
(sites contract §11.2, report contract §6.1); a failure before
the first problem attempt begins (an unsupported URL, a failed contest
listing, a refused selection) writes the `error` document
(`command: "fetch"`) instead.
`cpf status` shows each problem's latest fetch attempt, superseded and
unregistered upstream files, and `fetch_incomplete` while an interrupted
fetch is pending (storage contract §5.8.12).

`cpf fetch --history` lists every fetch record of the problem (storage
contract §5.8.10) and its latest attempt. It only reads: no lock, no
network or recovery. Omit the operand to use the selected problem. It
cannot be combined with `--only`, `--all-in-section`, `--disable-removed`,
`--offline`, `--create-on-failure`, `--from-html` or `--json` (2).

**Interrupting.** Ctrl-C ends a wait for the permit or a transfer without
sending another request, and members not started are not fetched; a
problem already committing its files finishes first. An interrupted
fetch is completed or rolled back by the next `cpf fetch` of that problem
or by `cpf fsck --apply` (storage contract §5.8.7).

**Creating a problem when the fetch fails.** When fetching a URL for a
problem you do not have yet fails for any site reason (a challenge page,
a network error or timeout, the request budget, a login page, an
unrecognized or unsupported page, `not_found`, …), cpf can create the
problem anyway. It goes in the same directory, with the same identity,
that a successful fetch would use. The URL is recorded; there are no
samples, no published limits and no title, and it is shown as `not
fetched yet`. Add tests with `cpf test add`. Later `cpf fetch .` (or the
URL again) fills in the title, limits and samples. Your tests stay as
they are; samples are added as `sample-1`, … (or `sample-1.r2` if you
already use that name).

In a terminal cpf asks:

```
Fetch failed (challenge). Create codeforces:1950-a without samples? [y/N]
```

Scripts, `--json` and the terminal interface must pass
`--create-on-failure` instead. Without a terminal and without the flag
nothing is created and the status is unchanged. For `not_found` cpf
first warns that the site reported the problem as nonexistent. In a
contest or section whose listing succeeded, one question (or the flag)
covers every member that failed; they are created with their contest
labels and added to the contest. If the listing fails, nothing is
created. A URL cpf does not recognize is still refused. A problem that
already exists is never replaced: a failed refetch only records the
attempt.

The global `--problem` flag is rejected (2): the problem is an operand.

| Status | Meaning |
|---|---|
| 0 | every selected problem was committed or unchanged (kept edits, including an edited sample whose upstream changed, removed samples and warnings are reported, not failures) |
| 2 | invalid arguments; `--only` naming a label that is not in the listing, or selecting more than 50 members; `--only` or `--all-in-section` with a selection they do not apply to; `--history` with `--json` |
| 7 | configuration error (configuration contract §3), including the `sites.*` and `http.*` keys |
| 8 | outside a workspace, lock busy, a local or unknown problem to fetch again; a problem refused (invalid records, an identity mismatch, an interrupted fetch that cannot be decided) or failed while writing (storage contract §5.8.4, §5.8.8); an approved placeholder could not be created |
| 9 | a conflict was kept (samples that cannot be matched, a file changed during the fetch, an edited metadata field); a problem committed with its metadata, history or journal step pending or not applied; in a contest or section, some members committed or unchanged and others failed; the contest record not updated after its members were committed; a problem that failed at the site was created as a placeholder (`--create-on-failure` or approval) |
| 11 | `--json` output could not be written |
| 12 | a site or network failure (sites contract §8.3: `auth_required`, `challenge`, `rate_limited`, `not_found`, `not_available`, `unsupported`, `unrecognized`, `parser_failure`, `network`, `offline_miss`) of the URL, the listing or every problem that failed (and no placeholder was created) |

Cancellation exits by the signal on Unix (status 6 otherwise). When several
rows apply, for one problem or across a contest, the order is 2, 11,
cancellation, 7, 8, 9, 12 (report contract §5.2): one refused member gives
8, and a contest in which some members failed at the site while others
were fetched gives 9.

```sh
cpf fetch https://atcoder.jp/contests/abc300/tasks/abc300_a
cpf fetch https://atcoder.jp/contests/abc300 --only A --only B
cpf fetch . --disable-removed        # fetch the selected problem again
cpf fetch --offline cses:1068
cpf fetch https://codeforces.com/contest/1950 --only A
cpf fetch https://codeforces.com/gym/100001/problem/A
cpf fetch https://open.kattis.com/problems/hello
cpf fetch https://yukicoder.me/problems/no/1
cpf fetch https://dmoj.ca/problem/aplusb
cpf fetch "https://acm.timus.ru/problem.aspx?space=1&num=1000"
cpf fetch "https://projecteuler.net/problem=1"
cpf fetch "https://onlinejudge.u-aizu.ac.jp/problems/ITP1_2_A"
cpf fetch "https://qoj.ac/problem/1"
cpf fetch "https://contest.ucup.ac/contest/4937" --only A
cpf fetch "https://uoj.ac/problem/1"
cpf fetch "https://usaco.org/index.php?page=viewproblem2&cpid=1444"
cpf fetch https://acmicpc.net/problem/1000
cpf fetch https://www.spoj.com/problems/TEST/
cpf fetch https://eolymp.com/problems/1
cpf fetch https://oj.uz/problem/view/APIO14_palindrome
cpf fetch https://www.luogu.com.cn/problem/P1001
cpf fetch https://quera.org/problemset/368743
cpf fetch "https://szkopul.edu.pl/problemset/problem/18l/site/?key=statement"
cpf fetch "https://loj.ac/p/1"
cpf fetch https://judge.yosupo.jp/problem/aplusb
cpf fetch https://yukicoder.me/contests/456 --only A
```

For Codeforces, USACO and infoarena file-I/O problems, creation records the validated
site names in `problem.toml`, for example `[config]` with
`io = { input = "paint.in", output = "paint.out" }`. Standard sides are omitted.
The informational `file_io_recorded` message confirms this; `cpf test` uses
those files. Refetch never edits `[config] io`: a difference emits
`file_io_changed` with both values and the hint `set [config] io in problem.toml`.
This includes filling a placeholder and each contest member. Invalid names or
colliding input/output names give `unsupported{file_io}` without publication.
Fetch JSON uses schema 4 and includes the site's `io: {input, output}` on
successful parsed problems (null sides mean standard I/O); failures and
placeholders omit it. Stress still refuses file-based I/O.

Library Checker prints this after downloading or keeping a checker:

```text
checker.cpp downloaded (testlib). To use it, add to problem.toml:
[check]
kind = "checker"
checker = { sources = ["checker.cpp"], support_files = ["testlib.h"], language = "cpp", profile = "testlib" }
and put your testlib.h next to it.
```

# Workspace status

```
cpf [--problem <ref>] status [--json]
cpf status <problem> | <contest> | contest:<contest> | --all [--json]
cpf status [<problem> | <contest> | contest:<contest> | --all] <filters> [--json]
```

`cpf status` shows, for each selected problem:

- its tags and workflow status (the value set by `cpf mark`, shown as
  `workflow: solved`) from `problem.toml`, kept apart from everything below;
- registered files that are missing (sources and support files of the
  solution, files named by `tests.toml`);
- untracked files: files no record names (not registered, not listed in
  `[files] created` or `[files] user`) and not hidden by `[workspace] ignore`;
- how the current files compare with the last completed `cpf test` run of the
  `solution` target, with that run's verdict and finish time;
- **Fetch status:** for a fetched problem, its latest
  fetch attempt, superseded and unregistered upstream sample files, and `fetch_incomplete` while an
  interrupted fetch is pending (see "Fetching problems"); `not fetched yet
  (placeholder)` for a problem created without a successful fetch;
- **Submission status:** the current submission and
  whether it is `stale` (see "Submission");
- **Archive status:** open archive transactions, reported on stderr with
  their id and unsettled count (`archive_incomplete`, see "Archiving").
  These are workspace findings, not per-problem JSON fields.

The comparison recomputes the source and test fingerprints from the current
files and configuration and compares them with the stored run fact:
`unchanged`, `source changed`, `tests changed`, `source and tests changed`, or
`unknown` (no fact, an unreadable, malformed or newer-format fact, or inputs
that cannot be fingerprinted; a note says which). `unchanged` means the
recorded inputs and build settings are equal, not that the program behaves the
same; when the run's build was a shell stage, whose script cpf does not
inspect, it is shown as `unchanged (capture unchecked: shell stage)`. A
`cpf test --profile` run is compared with the default profile's settings, so
it shows as `source changed`.

Without an argument the problem is selected as for every other command
(`--problem`, the current directory, then `cpf switch`). A name selects that
problem; if no problem has that name, the contest of that name, whose members
are shown in `contest.toml` order. `contest:<name>` always means the contest.
`--all` shows every problem in the selected layout, by name. Site scans
visit group/native directories; a cwd directly in a group selects nothing.
Local and remote identities, bare keys and contest/label references retain
their syntax; `<site>/<native>` is not a problem reference.

Filters (see "Filters" below) keep only the matching problems of that
selection; filters without a selection mean `--all`. Without filters the
command behaves as before.

Status only reads: it takes no lock, creates no file and never deletes
anything. `--json` prints one `status` document (report contract §6.1).

| Status | Meaning |
|---|---|
| 0 | status shown (findings such as missing files do not change it) |
| 2 | a filter value is not valid |
| 8 | outside a workspace, an unknown problem or contest, unreadable records |
| 11 | `--json` output could not be written |

# Tags and workflow status

```
cpf tag <target> <tag>...
cpf untag <target> <tag>...
cpf mark <target> <status>
```

`<target>` is a problem (`two-sum`, `local:two-sum`, `cses:1068`), `.` for
the problem the current directory or `cpf switch` selects, or, for `tag`
and `untag` only, `contest:<name>`. A name never falls back to a contest
here; use `contest:<name>`.

Tags are free-form words of 1–32 ASCII letters, digits, `-` and `_`,
starting with a letter or digit. They are compared ignoring ASCII case:
`DP` and `dp` are the same tag, and the first spelling is kept. `cpf tag`
adds tags that are not there yet; `cpf untag` removes them. Problem tags
live in `[problem] tags` of `problem.toml`, contest tags at the top level of
`contest.toml`; they are separate, so filtering problems by a tag never
matches a contest's tag. An `upsolve` tag can sit next to any status.

The **workflow status** is yours: `new`, `in-progress`, `solved`,
`skipped`, plus the names in `[status] values` of your user or workspace
configuration. A problem never marked counts as `new`. Passing tests never
changes it. The first `cpf mark p solved` records `solved_at`; later marks,
including solving again after reopening, keep that first time. Every change records `updated_at`; new
problems get `created_at`. Times are stored in UTC, as
`2026-11-24T10:00:00.000Z`.
Contests have no workflow status of their own; `cpf ls --contests` counts
their members per status.

The commands edit only these keys; comments, formatting and every other key
stay as they are. cpf rereads the file just before replacing it and, if an
editor changed it, starts over once from the new contents, then refuses. A
save that lands in the short moment between that last check and the
replacement is overwritten, as with every cpf record edit; an editor that
later saves an older buffer overwrites cpf's change. A key you wrote by hand that cpf
cannot read (`tags = "dp"`, an invalid date) is reported by `cpf status`,
`cpf ls` and `cpf fsck`, never rewritten: the command that would change it
refuses until you fix it. Such a key never stops builds or tests.

| Status | Meaning |
|---|---|
| 0 | done, or nothing to change |
| 2 | an invalid tag or status name, no tag, `--problem`, `mark` on a contest |
| 7 | `mark`: a status that is neither built-in nor in `[status] values` |
| 8 | outside a workspace, unknown target, unreadable record, a hand-written key cpf cannot read, lock busy, concurrent edits |

# Notes

```
cpf [--problem <ref>] notes [<problem>] [--path] [--json]
```

`cpf notes` creates an empty `notes.md` in the problem directory if there
is none and prints its state and workspace-relative path.
`$EDITOR "$(cpf notes --path)"` opens the notes file. An existing `notes.md`
is never changed. `--path` only prints the absolute path and creates nothing. Notes are plain text that cpf only reads (for
`cpf search`); they are never listed as untracked. `--json` prints the
`notes` document (report contract §6.1) instead of the human confirmation. Without `--path`, human output joins the state and path, for example `created problems/local/sum/notes.md`. Human paths within the workspace are relative to its root. A
problem operand together with `--problem`, or a contest target, is a usage
error (2). Exit 0; 8 when the problem cannot be resolved or, without
`--path`, `notes.md` exists but is not a regular file (`--path` only reports
that and exits 0; storage contract §5.9.5); 11 when `--json` output could
not be written.

# Listing and searching

```
cpf ls [<filters>] [--json]
cpf ls --contests [--tag <t>]... [--site <s>]... [--json]
cpf search [<term>...] [<filters>] [--no-notes] [--no-archives] [--root <dir>]... [--json]
```

`cpf ls` lists every problem with its workflow status, tags, title, dates
and contests, by name, then every entry of `problems/` that is not a usable
problem, with the reason. `cpf ls --contests` lists contests with their
tags and the number of members per workflow status. A remote problem whose
fetch state is `not_fetched` shows `(not fetched)` in place of the title.

`cpf search` takes 1–16 non-empty terms, each at most 256 bytes. Every term
must occur as a substring in at least one searched field: identity, title,
URL, a tag, stored valid workflow status or the first 64 KiB of `notes.md`
(`--no-notes` skips notes). Matching folds case and normalizes Unicode;
`e` also matches `é`. Terms can match different fields. It reads files
directly, without an index. One search reads at most
100 000 directory entries and files and 64 MiB; if a bound is reached,
notes are cut at 64 KiB, a file cannot be read or the search is
interrupted, the result says it is **incomplete** and why. Unreadable or
broken problems are always reported, never hidden behind "no matches".

## Archived listing and search

```
cpf ls --archived [<filters>] [--root <dir>]... [--json]
cpf ls --archived --contests [--tag <t>]... [--site <s>]... [--root <dir>]... [--json]
cpf search [<term>...] [<filters>] [--no-notes] [--no-archives] [--root <dir>]... [--json]
```

`cpf ls --archived` lists the snapshots in the archive roots instead of
the workspace: the roots of `archive.roots`, in order, then each `--root`, with root, path, snapshot id, completeness and
the problem's summary fields (archive contract §8). `--archived
--contests` lists contest snapshots. `cpf search` also searches every
snapshot's summary and the first 64 KiB of its notes after the workspace,
within the same bounds; `--no-archives` searches the workspace only.
Results say whether they are `active` or a `snapshot`. A root that is
missing or not an archive root is reported, never skipped silently; a
configuration error only makes `archive.roots` unavailable (reported):
archive configuration errors do not exit 7. An unknown `ls --status` value
is refused with the valid values, as for `cpf mark` (exit 2).
Without archive roots, the listing suggests `--root <dir>` or `archive.roots`.
There is no timeout for a slow network root:
Ctrl-C prints what was found so far (see "Interrupting jobs"). Archive
reads take no lock and write nothing. Listings use the frozen summary,
ordered by root and then layout path and snapshot id. Incomplete contest
snapshots are listed too. With no configured or explicit roots, archived
listing says `no archive folders are configured; pass --root <dir> or set archive.roots`. Links and special files are never
read. The workspace and all archive roots share the search entry and byte
bounds; a malformed summary or missing manifest is reported with its path.
`--root` appends roots for these readers and requires `--archived` on `ls`.
Roots must be absolute or start with `~/`; invalid reader roots are findings,
not configuration exits. `--no-archives` skips all roots, including `--root`.

`--json` writes an `ls` or `search` document (report contract §6.1).
Problem rows and search hits have `origin: "snapshot"` and a `snapshot`
object with `id`, `kind`, `root`, `path` and `complete`, or
`origin: "active"` and `snapshot: null`. Contest rows also have `snapshot`.
`ls.kind` is `problems`, `contests`, `archived` or `archived_contests`.
Search reports matched fields,
up to 16 matching notes line numbers per hit, findings, `incomplete_reasons`,
`entries` and `bytes_read`, plus `notes` and `archives` flags.

## Filters and exit status

Filters are the same for `ls`, `status` and `search`:

`-q, --query <query>` accepts one query string. Quote it for your shell:

```sh
cpf ls --query 'tag:dp,greedy -status:solved'
cpf status -q '(tag:dp | tag:graphs) site:codeforces'
cpf search -q 'title:"two sum"'
cpf search sum --query 'site:local -tag:archived'
```

Plain words fuzzy-match the problem name/key, title and tags: letters must
appear in order, ignoring Unicode case. Space-separated words must all match.
Consecutive letters, word starts and exact substrings score higher. Results
with words (including `title:` values) sort by total score, keeping the previous
order for ties. Field-only queries keep the normal order.

The full grammar is:

```text
query   := or
or      := and (("OR" | "|") and)*
and     := unary unary*
unary   := "-" unary | atom
atom    := "(" or ")" | field | word
field   := name ":" values
values  := value ("," value)*
value   := bare | '"' quoted '"'
word    := bare | '"' quoted '"'
```

NOT (`-`) binds most tightly, then AND (juxtaposition), then OR. `OR` is a
keyword only as an entire uppercase token; `|` means the same thing.
Parentheses group expressions. Put no spaces around `:`. A quoted value can
contain spaces; inside quotes, `\"` escapes a quote and `\\` a backslash.
Quoted text still uses fuzzy word matching, rather than requiring a phrase.

| Field | Match |
|---|---|
| `tag:` | exact tag, ignoring ASCII case |
| `status:` | workflow status, including custom values and implicit `new`; valid status tokens follow the same rule as `--status` |
| `site:` | site token, or `local` |
| `contest:` | membership by contest name/key |
| `name:` | exact problem name/key or identity |
| `title:` | fuzzy words against the title alone |
| `solved:`, `created:`, `updated:` | local-day ranges, with the same syntax as the date flags below |
| `archived:` | archive-day range, meaningful in `ls --archived` and `search` |

Comma-separated field values mean any of them: `tag:dp,greedy` matches either
tag, and `-tag:dp,greedy` matches neither. `-word` excludes a fuzzy match.
Every existing filter flag and every positional `search` term combines with
the query by AND; positional terms continue to search metadata and notes.
`search` accepts a query without positional terms.

Malformed queries fail without evaluating a prefix, with exit 2 and
`query:<column>: <message>` (1-based character columns), also in the usual
JSON error document. The workspace `/` filter and `cpf switch` picker use
this same syntax. An invalid edit shows its error while retaining the last
valid results. Contest headings in the workspace match plain words in their
name, or appear when a member matches.

| Flag | Keeps problems |
|---|---|
| `-q, --query <query>` | matching the shared query above |
| `--status <s>` | with that workflow status (repeat for any of several); `ls` rejects values outside the built-ins plus `status.values`, listing the valid choices |
| `--tag <t>` | with that tag (repeat: all of them) |
| `--site <s>` | from that site (`local`, `atcoder`, `cses`, `codeforces`, `kattis`, `yukicoder`, `dmoj`, `timus`, `poj`, `hackerrank`, `hackerearth`, `algotester`, `ecnu`, `infoarena`, `dotcpp`, `koistudy`, `aceptaelreto`, `jutge`, `laptrinhonline`, `mcpt`, `husc`, `librarychecker`, `projecteuler`, `qoj`, `ucup`, `uoj`, `usaco`, `aoj`, `loj`, `luogu`, `quera`, `szkopul`, `boj`, `spoj`, `eolymp`, `ojuz`, `tioj`, `ntucpc`, `nthu`, `nzoi`, `toph`, `matcom`, `codechef`, `zerojudge`, `informatics`; repeat for any) |
| `--contest <c>` | listed in that contest (repeat for any) |
| `--created <range>`, `--updated <range>`, `--solved <range>` | with that date in the range |
| `--archived-in <range>` | archived in the range (active problems restored from a snapshot, and snapshots with `--archived` or in `search`) |

A range is a day `2026-11-24`, `2026-11-01..2026-11-24` (inclusive),
`2026-11-01..` or `..2026-11-24`, in your local time zone (`TZ`, else the
system setting); times are stored in UTC and converted, so a problem
solved at 00:30 local time counts for that local day, also across DST
changes. Different flags must all match.

The JSON writers use `ls`/`status` schema 3 and `search` schema 2. They
include `query` (null when absent) and an integer `score` on each result row
when the query contains fuzzy words. With OR, the best matching branch
contributes its score; negation contributes zero. The `ls` problem rows also
include `date_only`, naming stored date fields that represent days rather
than instants, so UI filters preserve local-day semantics.

These commands only read: no lock, no file created. They start no program,
so they work the same on Linux, macOS and Windows, as do `tag`, `untag`,
`mark` and `notes`.

| Status | Meaning |
|---|---|
| 0 | listed or searched (also when incomplete or with findings) |
| 2 | invalid flags, filter values or search terms; a problem-only filter with `--contests`; `ls --root` without `--archived` |
| 8 | outside a workspace, `problems/` or `contests/` unreadable, an unknown `--contest` |
| 11 | `--json` output could not be written |

`cpf search` and `cpf ls --archived` exit by the signal when interrupted
on Unix (status 6 otherwise).

# Build reuse and cache maintenance

Builds run afresh unless `[build] cache = true` or `--cache` enables the
best-effort cache for deterministic builds. Every building command accepts
`--cache` / `--no-cache`: `build`, `run`, `test`, `cmd` with `needs_build`,
`stress`, `submit` / `submit-prep`, `interactor-test`. `--no-cache` wins
if both flags are given. Ineligible builds still build normally; shell
builds, non-run cwd and external submission artifact-test builds are
ineligible. Cache flags do not enable a command refused for its problem kind.

```toml
[build]
cache = true                    # default false
cache_bytes = "1GiB"             # default cap, LRU target
cache_salt = "toolchain-2026-12"  # default empty
```

Keys include captured file bytes/paths/modes, composed argv/env/limits,
platform, build-program path/digest, artefact declaration and salt. Eligible
misses use stable per-key paths; verified hits are successful builds with
provenance and job-local artefact copies. Failed builds are never reused.
External headers/libraries, compiler backends, wrappers, time and host state
are not fully tracked. After changing those, bypass, clear or change salt.
Fingerprints remain source-based; reports additionally identify the actual
artefact digest and cache source job (contracts C §9.3, E §2.2, S §6.6).
S §6.6 defines the complete manifest wire schema, typed recipe slots,
file modes, tree entries and bounded validation rules.

```
cpf cache clear [--json]
```

Needs a workspace, no problem. Clears build entries only; busy entries are
skipped under their locks. Exit 0 means clear (including an empty cache),
8 means busy keys or removal errors remain; retry safely. Other statuses
are 2 usage, 7 relevant configuration, 11 delivery and cancellation.
`--json` emits `cache_clear`; no job or events stream. `cpf prune` runs
configured job retention plus build-cache LRU eviction (no job, JSON or
events); it keeps busy/newer entries, returning 0 for a completed pass even
if soft targets remain unmet, 8 for storage errors, 7 config, 2 usage or
cancellation. It never prunes saved failures or submit versions. Job-only
pruning does not delete cache entries.
`cpf doctor` prints cache enablement, absolute location, logical bytes,
entry count, cap and target eligibility with reason. It never fills or
clears the cache. Inaccessible size/count are unavailable, never zero.

# Output-only judging

```toml
[problem]
kind = "output_only"

[output_only]
files = "outputs/{test}.out"     # default

[check]
kind = "compare"                # or checker, with the ordinary role spec
```

`cpf test [--case <id>] [--json | --events[=output]]` captures the selected
submitted files, then runs only declared validators and judges. Paths must
be injective across all enabled tests, contained in the problem, and regular
files without links; capture enforces the effective run stdout cap while
reading (default 64 MiB). Missing gives `WA: missing submitted output`,
oversized gives `OUTPUT-REJECTED`, both zero credit and exit 1. Open/read/
copy errors give infrastructure (10); they never mark a submission wrong.
Scoring, groups, named per-test checkers and answer policy work as for batch.
No solution language, build, run or invented execution is needed. Reports
name the captured mapping including missing markers and submitted-output
relationships (C §9.4, E §5.7, report §§2.16, 4.16).

`run`, `build`, `stress`, `interactor-test` and dependent custom commands
refuse with 7, "the problem is output-only". A helper that produces files
can be run separately. `cpf submit` aliases `submit-prep`; local output-only
copy/packaging submission is submission contract §17. An optional
`[output_only.submit]` stage receives `{submit_dir}` populated with the
frozen set; generic packaging is untested (`test = false`), with no remote
upload or automatic site format. Missing/oversized files refuse submission
(7), I/O failure is infrastructure (10). Run `cpf test` to judge the set.

# Two-pass judging

```toml
[problem]
kind = "run_twice"

[check]
kind = "checker"
checker = { sources = ["checker.cpp"], language = "cpp", profile = "testlib" }

[check.run_twice]
bridge = { sources = ["bridge.cpp"], language = "cpp", profile = "testlib" }
checker_run1 = false             # optional; default false
```

`cpf test` runs validator if declared, S with `CPF_RUN=1`, optional bridge,
fresh S with `CPF_RUN=2`, then final checker/comparator. Without bridge,
pass 1 stdout is pass 2 input verbatim. The bridge is a judge using the
testlib exit/report protocol; its stdout becomes pass 2 input only after
`ok`. WA/PE rejects, crash/protocol/own-limit failure is checker failure
attributed to bridge. The final judge gets original input/answer and pass 2
output; `checker_run1 = true` also declares an extra run1 file argument.
For catalog judging it requires a main or named checker used by an enabled
test. Stress validates it against the effective main judge instead: true
requires `[check] kind = "checker"`, independent of catalog tests/overrides.
Every stage has separate limits, capture and measured usage. The first
failing eligible stage decides; reports/human labels identify run 1, bridge
or run 2 (C §9.7, E §2.3, report §2.17).

`cpf build` builds S once; `cpf run` refuses (7, "run-twice needs cpf test").
Two-pass `cpf stress` search, shrinking and replay run both sides through
both passes and their optional bridge. Brute pass 2 supplies the answer;
a final checker self-checks the brute before the candidate runs. Submission
artifact testing supports two-pass. File-based I/O, interactor-test,
custom `for_each_test` commands and persistent multi-case sessions refuse.
`CPF_RUN` is injected last, only into S/brute passes; there
is no `{run}` placeholder or persistent process shared between passes.

# Transcript playback

`[check.interactive] persistent` accepts a boolean, default `false`. `true`
requires relay mode and interactor-only judging. `cpf test` and declared
solutions in `cpf interactor-test` run one S process across the selected
ordered cases. The first failure ends the session and later members are
`not_run{session_ended}`. Repeated ids in one persistent selection refuse (7).
Stress, `cmd` with `for_each_test`, run-twice, file I/O and solution-side
playback refuse persistent sessions (7); `test --jobs N` with `N > 1` is a
usage error (2).

`cpf test --rerun <job>` preserves persistent membership and its order,
including accepted prefixes and unstarted members, and reuses recorded S/I
seeds. Add `--case` to build a shorter session in that recorded order. A
previously unstarted I draws a fresh seed only if it starts. Persistence and
seed declaration changes refuse before job creation; an unavailable required
S seed refuses (8). Reruns publish neither facts nor after-test hooks.

Persistent failures retain a format-3 transcript for the failed case. Use
`cpf interactor-test --replay-transcript <job>/<test-id-or-interactor-run-id>`
(with optional `--eager`) to replay that case against a fresh current
interactor. Its stdin closes at the recorded case boundary. Solution playback
is unavailable because a case depends on earlier cases; changing the current
configuration does not make a persistent source eligible.

Human output starts with `persistent session: n cases`, prints each verdict,
and prints the shared solution's resources once. History and the per-case
transcript view show `k/n`; transcript playback keys `P`/`E` use the interactor.
Active Live position integration and native engine/CLI/UI verification remain
pending. See [configuration §9.1.1](contracts/config.md#911-keys).

```
cpf test --replay-transcript <job>/<test-id-or-run-id> [--replay-binaries] [--eager]
         [--profile <p>] [--deadline <d>] [--cache] [--no-cache]
         [--json | --events[=output]]
cpf stress --replay-transcript <failure-id> [--replay-binaries] [--eager]
           [--profile <p>] [--deadline <d>] [--cache] [--no-cache]
           [--json | --events[=output]]
```

Solution-side playback is a **diagnostic heuristic**, using a retained
failed test or a saved failure's candidate transcript. Only complete,
gap-free, verified format-2 session traces qualify; direct, removed,
old-format or replay-created traces refuse (7), corrupt/unreadable source
metadata/hash mismatch is 8. No interactor, checker, generator or brute runs.
`<job>/<test-id>` requires exactly one candidate session for that test in
the job, counting occurrences before transcript eligibility checks. Repeated
tests such as `--case a --case a` refuse with 7 and list their S run ids.
Use `<job>/<run-id>` with the S run id to select one occurrence explicitly;
the report's source records that run id. An absent target or a suffix
identifying different sessions as test id and run id also refuses with 7
(C §9.6).
Current S is built by default. `--replay-binaries` uses preserved S on the
same OS/arch (missing program is 7); it is a valueless modifier in this
syntax and conflicts with profile (2). For job sources the selected solution
run's bounded, digest-verified `spec.json` supplies explicit OS/architecture,
so retained Python/Java programs can replay on the same host platform.
Native executable headers are also checked. Jobs predating OS/architecture
recording still refuse portable programs (7, with a predates message);
matching native headers remain eligible. Saved stress failures carry explicit
OS/architecture. Without
transcript playback, stress keeps its ordinary
`--replay-binaries <failure-id>` syntax.

Paced mode feeds only the prefixes actually forwarded I→S, gated on the
recorded count of S bytes observed at each partial write, and reproduces
stdin close in that order. `--eager` removes gates, feeding all forwarded
prefixes as backpressure permits, then closing stdin. It does not feed an
unforwarded suffix. Live sessions keep draining I's pipe and queued output
after I exits, closing S stdin after EOF and queue drainage under existing
bounded teardown rules. Playback reproduces that actual recorded close at
its position in the stream. Every observed S byte is compared with recorded
S output.
Idle bound is the source's nonzero bound, else 1 s; normal deadlines/limits
still apply (E §9b). Outcomes are `matched`, `diverged` (first offset),
`premature_eof`, `extra_output`, `stalled`, with S termination compared
separately. Matching bytes alone is no acceptance or reproduction claim.

Exit 0 requires matched bytes and matching termination; reliable mismatch,
stall or different/unknown termination exits 1. Build 3, config/source
eligibility 7, workspace 8, infrastructure 10, delivery 11 and cancellation
keep ordinary precedence. Reports have top-level `replay`, S's ordinary
execution and a new trace, no judged tests or run fact. `--eager` without
playback, multiple selectors, `--rerun`, `--case`, seed/search/shrink options
with playback are usage errors (2). Commands run on Linux/macOS; Windows
refuses before admission (10, after phases 1–2/early refusals).
Interactor-side playback is supported through `cpf interactor-test
--replay-transcript SOURCE [--eager]`; see Interactor test below.

# Stress testing

Stress supports batch, interactive and two-pass problems on Linux and macOS.

```
cpf [--problem <ref>] stress [--profile <p>] [--deadline <d>] [--seed <u64>]
                             [--iterations <n>] [--time <duration>] [--keep-going]
                             [--no-iteration-progress]
                             [--shrink] [--shrink-attempts <n>] [--shrink-time <duration>]
                             [--cache] [--no-cache] [--json | --events[=output]]
cpf [--problem <ref>] stress --replay <id> [--profile <p>] [--deadline <d>] [--json | --events[=output]]
cpf [--problem <ref>] stress --replay-binaries <id> [--json | --events[=output]]
cpf [--problem <ref>] stress ls [--json]
cpf [--problem <ref>] test add --from-stress <id> [--group <name>]
```

`cpf stress` runs the selected problem's solution against generated inputs
until a budget is used up or an iteration fails. The generator and
brute-force reference come from `[stress]` in `problem.toml` (configuration
contract §9.2); the optional validator and judging come from `[check]` (§9.1).
Each iteration `k` uses seed `start + k`:
`--seed` sets the start (decimal u64 without a sign or leading zeroes,
except `0`), otherwise a random start is printed and recorded,
so the run can be repeated (stress contract §3.2). The budgets are
`--iterations` (positive decimal u64; default `[stress] iterations`,
10 000) and `--time` (default `[stress] time_s`, 60 s); the time budget only stops new
iterations. Without `--keep-going` the first failing iteration stops the
job; an infrastructure failure always does (§5). The job is a managed job
like `cpf test`: `--json` prints its report, `--events` streams iteration
events (report contract §§6, 7), and its working files are released after
every iteration, so any number of iterations runs in bounded space (§6).
`--no-iteration-progress` suppresses human iteration notices, including
time-based passing notices. Sample results, the final summary and machine
events are still emitted.

For an interactive problem, each iteration runs the generator, optional
validator, a brute session and then a candidate session. Each session uses
its own interactor and optional follow-up checker, with the same generated
input and derived interactor and solution seeds. The brute must pass or
receive full credit before the candidate runs. Interactive stress requires
a brute and `answer = "none"`; transcripts are evidence, never compared.
An interactive iteration starts at most eight runs (two-pass at most ten).
Two-pass stress uses fresh brute and candidate passes with `CPF_RUN=1`/`2`;
each side runs its own bridge. Its final checker must accept/full-score the
brute self-check before any candidate stage starts. Replay uses the saved
original input through the complete two-pass pipeline.
Judge failures and reference failures
are reported separately from candidate failures.

A failing iteration is saved under `<problem-dir>/stress/failures/<id>/`
with its input, outputs, seeds and, when available, the brute answer
(stress contract §7; at most 20 per job). Its id is
`f-<epoch>-<job>-<iteration>` (§7.1). `cpf stress --replay <id>`
rebuilds the current sources and runs that iteration again with its saved
input and seeds; `--replay-binaries <id>` runs the saved programs instead,
when they were preserved and on the same OS and architecture (§8). A
replay says whether the failure reproduced (same class), or reports "not
reproduced" with the saved and replay classes. A passing replay does not
prove a fix or promise deterministic behavior or equivalent timing. The
generator runs again only for a saved generator failure; other replays use
a verified copy of the saved input. Replay never saves another failure.
Ordinary `--replay-binaries <id>` conflicts with `--profile` and
`--deadline` (2); transcript playback instead permits a deadline override
and uses a valueless binary modifier. `stress ls` cannot be combined with
search/replay/cache job options.

Size-guided search is configured and invoked as follows:

```toml
[stress]
generator = { sources = ["gen.cpp"], language = "cpp" }
brute = { sources = ["brute.cpp"], language = "cpp" }
size = { min = 1, max = 1000 }
shrink = true                   # default false; or --shrink
shrink_seeds = 8                 # additional seeds per size
shrink_attempts = 64
shrink_time_s = 30

# In the generator's language run stage, declare e.g. argv =
# ["{artifact}", "{size}"]; cpf appends the generator seed last.
```

`cpf stress --shrink [--shrink-attempts <n>] [--shrink-time <d>]` requires
size and a generator argv/shell-args `{size}` placeholder (otherwise 7).
Search uses max size; only candidate failure is shrunk. The full original
is saved first. Sizes ascend from min: repeatedly take
`min(M − 1, 2 × previous)`, where M is max, stopping before a next size
≤ previous or ≥ M; min ≥ M schedules nothing. Stop doubling at the first
size with a matching attempt. Then, if there is a previous all-seed passing
size p and first matching size s, refine with up to 8 distinct sizes
`p + floor(i × (s − p) / 9)` for i = 1…8 strictly between p and s, ascending;
stop refinement at its first matching size. At each size try the original
seed then up to `shrink_seeds` deterministic extra seeds, stopping those
seeds immediately on a match and advancing to refinement/the next scheduled
size, or finishing if none remains (stress §8.1). Every attempt reruns
validator, brute and judges; a non-monotone failure is allowed. Match means the same verdict
category (below threshold for scores), not the same defect. Best means
smallest declared size, then input bytes, with first attempt breaking ties.
No input/transcript bytes are deleted.

The separate 30 s / 64-attempt default budgets start after original saving;
they stop admissions and allow a live attempt to retire. Report `shrink`
gives attempts/from/to/stop, never `minimal`; per-attempt records live under
`shrink/`. Stop reasons include `schedule_exhausted`, `budget`, `attempts`
and interruption/infrastructure reasons (stress §8.1). Shrinking conflicts
with `--keep-going` and all replay selectors (2 for explicit flags; a
configured shrink plus keep-going is 7). `--shrink-attempts` is 1..1000;
`--shrink-time` uses the positive duration grammar (1 ms–24 h). Supplying
either budget flag also enables shrinking, even without `--shrink`.

A committed improvement has id `<original-id>-s`, with `shrunk_from`
pointing to the immutable original. Ordinary replay and `test add
--from-stress` given the original id prefer its verified committed shrunk
sibling. An absent sibling falls back to the original; an unreadable,
malformed or mismatched sibling refuses (8). A `-s` id selects that child
directly. Replay reports both requested and resolved ids, and `stress ls`
lists both directories separately. Cancellation or publication failure
keeps the original; a failed publication reports the staged best and error.

`cpf stress ls` lists the saved failures with their class, reason,
iteration and seed; `--json` writes the `stress_failures` document
(report contract §4.15). It never verifies hashes: they are checked when a
failure is used. `cpf test add --from-stress <id>` registers a saved
failure's input, and its answer when the brute answer was validated, as
a test `stress-<n>` (§2.4). Interactive failures preserve transcripts and
extracted `tout` files; promotion registers their input without an answer.
Promoting the same failure again prints its existing test id and
`already added as test <id>; nothing added`, with exit 0. The original and
shrunk ids share this history. Removing that test from the catalog permits a
new promotion; saved failures remain unchanged.

`--seed`, `--iterations`, `--time` or `--keep-going` with `--replay` or
`--replay-binaries`, both replay options together, `--iterations 0` and an
id outside the id grammar are usage errors (2). A seed range that would
pass `u64::MAX` is refused before anything runs (7). Saved failures are
your work: `cpf clean` never removes them and `cpf gitignore` offers them
only as a comment.

On Windows, `cpf stress` in every mode is refused with status 10 before
anything is created (7 first for a configuration error);
`cpf stress ls` and `cpf test add --from-stress` work on every OS.

| Status | `cpf stress` |
|---|---|
| 0 | every iteration passed (a replay: its iteration passed) |
| 1 | the solution failed an iteration (`candidate_failure`), also in a replay |
| 3 | a build failed (solution, generator, validator, brute or judge) |
| 4 | no iteration ran (`no_iterations`) |
| 5 | a generator, validator, brute or judge failed, so no verdict on the solution |
| 7 | configuration or plan error, an unsupported problem kind; a replay of a failure saved for another problem shape, or `--replay-binaries` without the needed programs or on another OS or architecture |
| 8 | workspace error, an unknown or unusable saved failure |
| 10 | a program could not be run or observed reliably, an iteration's files could not be released (`stress_cleanup_failed`), Windows |
| 11 | `--json` or `--events` output could not be written |

`cpf stress ls`: 0 (any entries, any state), 8, 11. `cpf test add
--from-stress`: 0, 8 (the failure is not valid or its files differ from
its record; nothing published), 9. Cancellation exits by the signal on Unix
(status 6 otherwise).

```sh
cpf stress --iterations 100000 --time 5m
cpf stress --seed 4242 --keep-going --json > stress.json
cpf stress ls
cpf stress --replay f-0123456789abcdef0123456789abcdef-12-417
cpf test add --from-stress f-0123456789abcdef0123456789abcdef-12-417
```

# Interactor test

```
cpf [--problem <ref>] interactor-test [--case <id>]... [--profile <p>] [--deadline <d>]
                                    [--cache] [--no-cache]
cpf [--problem <ref>] interactor-test --replay-transcript <SOURCE> [--eager]
                                    [--profile <p>] [--deadline <d>]
                                    [--cache] [--no-cache] [--json | --events[=output]]
```

With `--replay-transcript`, SOURCE is `<job>/<test-id>`, `<job>/<I-run-id>`
or a saved stress failure id. The current interactor is built and run alone;
no `[check.interactor_test]` declaration is needed. A test-id selector must
identify exactly one session before eligibility filtering (ambiguity refuses
7 and lists I run ids). The same verified, complete format-2 failed relay
transcript rules apply as solution playback. Original frozen input and answer
must be retained in the source job/failure bundle; missing required data
refuses 7 with `interactor playback needs the recorded test input`. Answer
may be absent when current answer mode is none. Current test files are not
substituted. Each replay has fresh run, `tout` and report paths; recorded I
seed is retained for current argv/env seed policy.

Paced playback feeds recorded S→I forwards after the preceding recorded
I-output byte count has been observed; `--eager` removes these gates. I stdin
closes at its recorded close. Outcomes are `matched`, `diverged` (first
offset and expected/actual byte), `extra_output`, `premature_eof`, `stalled`.
The idle gate bound is the source's nonzero `idle_us`, else 1 s. The ordinary
judge table compares I's exit/APPES own judge result with its recorded result;
termination is compared separately. Reports use schema 2 and the diagnostic
verdict with empty tests. Human output labels `interactor` playback and adds
termination and judge matched/differed/unknown lines; History calls it
`interactor playback`.

Exit 0 requires matched bytes, termination and judge result; other reliable
diagnostics exit 1. Build 3, config/source eligibility 7, workspace/corruption
8, infrastructure 10, delivery 11 and cancellation keep ordinary precedence.
Windows refuses before admission (10). `--case`, `--rerun`, `--jobs`,
`--watch`, multiple sources and `--replay-binaries` are usage conflicts/errors
(2); `--eager` requires playback. JSON/events are available for playback only.

Without playback, `cpf interactor-test` checks an interactive problem's interactor against
the known solutions declared in `[check.interactor_test]` of
`problem.toml`: `good` solutions it must accept and `bad` solutions it must
reject (configuration contract §9.1.7). Passing it does not prove that an
adaptive interactor is correct; it only catches interactors that accept a
known wrong solution or reject a known right one.

Each declared solution, the `good` ones in order and then the `bad` ones,
is judged in its own job exactly as `cpf test` judges the solution: the
same tests (`--case`, else every enabled test), the same `[check]`
settings, interactor, seeds and display profile. `--profile` and
`--deadline` apply as for `cpf test`. Each job has its own directory under
`.cpforge/runs/` and its `report.json`, with the solution named `good-<i>`
or `bad-<i>` (from 1). These jobs publish no run fact and run no
`after_test` hook: the declared solutions are not your solution.

- A `good` solution meets its expectation when every selected test passes
  or scores the full per-test scale, with at least one test, independent of
  group totals and selection.
- A `bad` solution meets its expectation when at least one test gets a
  solution verdict (wrong answer, presentation error, time limit, idle,
  session limit, output limit, memory limit, runtime error) or a score
  below the full scale.

A job that cannot judge (a build failure, a checker or interactor failure,
a configuration, workspace or infrastructure error, cancellation) stops the
command: later solutions are listed as not run. On stderr each solution
gets one line: role and index, job id, verdict and whether the expectation
was met; then a summary. Without playback, `--json` and `--events` are
usage errors (2); the per-job reports carry the details.

The command requires the problem kind `interactive` with
`[check.interactor_test]`, and at least one declared solution (7
otherwise). On Windows it is refused with status 10 before any job is
created (7 first for a configuration error).

| Status | Meaning |
|---|---|
| 0 | every expectation was met |
| 1 | a `good` solution failed, or a `bad` solution passed |
| 3 | a build failed (a declared solution, the interactor or the checker) |
| 4 | an expectation could not be decided: a `good` solution not fully checked (no answer, no tests, an incomplete score), or a `bad` solution that neither passed nor failed or scored below the full scale on any test |
| 5 | the interactor, the checker or a validator failed |
| 7 | configuration or plan error, wrong problem kind, no declared solution |
| 8 | workspace error |
| 10 | a program could not be run or observed reliably; Windows |

When several apply, over all jobs, the order is that of report contract
§5.2: 7, 8, 10, 3 and 5 come before 1, then 4, then 0. Cancellation exits
by the signal on Unix (status 6 otherwise).

# Submission

`cpf submit-prep` source-copy mode is available on Linux, macOS and Windows,
including `--copy`. Stage mode is available on Linux and macOS: it runs
the configured tool, then builds and judges its artifact outside the workspace.
`--no-test` or `submit.test = false` publishes an untested artifact instead.
Windows refuses stage mode with status 10 after configuration and early
problem-kind checks.

```
cpf [--problem <ref>] submit-prep --path
cpf [--problem <ref>] submit-prep [--source-copy] [--test | --no-test] [--profile <p>]
                                  [--judge <name>] [--copy | --no-copy]
                                  [--cache] [--no-cache] [--json | --events]
```

`--test` explicitly enables artifact testing in stage mode even when
`submit.test` is false; `--no-test` skips it. These flags conflict. `--test`
requires stage mode, and cannot be combined with `--source-copy`.

`cpf submit-prep --path` prints the absolute current primary path, or the
version's `files/` directory when it has no primary, on one line. It accepts
only `--problem`, takes no lock and builds or runs nothing. Without a usable
current version it exits 8: `no submission yet; run cpf submit-prep`.
If sources changed since preparation, it still prints that current path on
stdout and warns on stderr: `cpf: warning: sources changed since this version
was prepared; run cpf submit-prep`. A failed newer preparation does not replace
the current version.

Set `submit.link = true` in user or workspace configuration to maintain a
relative link in the problem directory: `submit.cpp` for a C++ primary,
`submit.py` for Python, or `submit` to the version's `files/` directory when
there is no primary. The default is false. Every publication that updates
`current` updates this link too. A regular file or directory at its path is
preserved with a warning; publication remains successful. Link failures are
warnings; Windows prints a note that links are not supported.
Status treats these links as cpf-managed. `cpf fsck` reports missing or
incorrect links and `--apply` repairs them against `current`. `cpf clean`
preserves the current version and any version still referenced by a managed
submission link. Archive snapshots omit these convenience links; retirement
removes them and restore restores the sources without the links.

`cpf submit-prep` prepares what you submit to the judge and keeps it as an
immutable version under `.cpforge/submit/<p>/`, with a `current`
reference to the latest one (submission contract §8). It never submits
anything. A failed stage preparation prints `submit-prep: not published:` with
the failing test and verdict, compiler diagnostics, tool exit and captured
stderr, or version expectation and printed line, as applicable. No tests gives
an add-test / `--no-test` hint. Any retained unpublished output is labelled
`rejected file:`, never `path:`. Captured diagnostics are escaped and bounded
to 20 lines / 4 KiB per stream.

Human output starts with `Prepared <problem> (copy of source, not tested)` for a source copy, or names the submission tool and test status for a staged submission. It prints `path: <workspace-relative path>` for the primary file, then
`also: <workspace-relative path>` for each other published artifact in manifest order.
Each file path is followed by ` (<n> bytes)` below 1024 bytes, otherwise
` (<n> bytes, <x> KiB)` with KiB rounded to one decimal, for example
`(42183 bytes, 41.2 KiB)`. Sizes come from the recorded artifact bytes;
unknown sizes and directory paths have no suffix. cpf only shows the size;
it does not check or enforce judge source-size limits.
It lists at most 16 other files, followed by `also: … and <n> more files in
<files dir>` when needed. With no primary, `path:` names the version's
`files/` directory and there are no `also:` lines. The submit URL, when
known, follows these paths, then warnings. Machine output already includes
`submission.files` (the first 16 artifacts) and `files_count`.

- **Source copy** (when the effective language has no `submit` stage,
  including a generic or matched-site `submit = false`, or with
  `--source-copy`): the solution's files (`solution_files`, else the
  sources and support files of the solution target) are copied as they
  are, without building or testing (`untested`). An explicitly empty
  `solution_files` is refused: nothing to submit (7).
- **Stage mode** is selected when the language has a
  `[languages.<l>.submit]` or matched `[sites.<site>.languages.<l>.submit]`
  stage (submission contract §3.2), unless
  `--source-copy` overrides it. The job captures the sources, probes the
  tool version when configured, runs the submit stage and validates its
  output. By default it builds and judges the artifact on every enabled
  test, using the selected checker (including testlib). Interactive artifacts
  run solution/interactor sessions exactly as `cpf test` does, including
  follow-up checking and the report's `session` member. Only a passing
  artifact, or a full aggregate score, is published as `tested`. With
  `--no-test` or `test = false`, it publishes as `untested`; build and run
  stages are then not needed. A missing version probe produces a
  `tool_unpinned` warning.

Submit tables merge in this order: user generic → workspace generic → user
site → workspace site. Commands and `version` replace as units. A site's
`submit = false` selects source copy there while other sites retain stage
mode. `cpf config show --origin` reports the effective mode and its origin.
The submit table's optional `profile = "judge"` selects the artifact test's
build and run profile; CLI `--profile` overrides it. The profile must exist
for the language in the effective generic or matched-site profiles; unknown
names are phase-2 errors with suggestions. Source copy ignores the table's
profile; CLI `--profile` with source copy remains a usage error.

The artifact test uses a fresh directory outside the workspace containing
only the artifact and provided files. Its source-consuming stage passes
an operand guard that also rejects captured workspace inputs. This is an
accident check, not a sandbox: absolute includes, imports or file opens,
inherited include/import environment variables, wrapper programs and shell
script text can still access workspace files. These limits are specified
in [submission §1.2](contracts/submit.md#12-what-it-narrows-scope-changes-design-ratification).
`submit.test_dir` chooses the external base; it must exist outside the
workspace. The directory is removed after the job. `fsck` reports leftover
external records and their directory state; `clean --apply` removes proven
leftovers through inactive jobs, preserving directories without a matching
marker and jobs whose records are unreadable or need a newer cpf.

The new version becomes `current` only after it is complete. On stderr:
`submission <id> (<mode>, tested|untested)`, the path of the file to
submit and, when known, the judge's submit page. `--copy` (or
`submit.clipboard = true`, overridden by `--no-copy`) copies the primary
file to the clipboard: `pbcopy` on macOS, `wl-copy` or `xclip` on Linux,
the Win32 clipboard on Windows with no process; a clipboard failure is a
warning and never changes the status (§9.3). Copying requires a single
primary file of at most 4 MiB; artifact sets without a primary and larger
files are skipped.
Unix helpers have a two-second wall deadline. `--json` prints the `submit`
document in source copy; stage mode uses the job report (report contract
§6.1); `--events` is for stage mode only. `cpf status` says when the
current submission is `stale` (sources changed since); `cpf clean`
removes unreferenced versions, preserving any version targeted by a managed
submission link.

`cpf submit` is a visible alias of `cpf submit-prep`. `--judge <name>`
overrides the submit stage's configured `judge` value (otherwise the
problem's non-local site is used). A local problem must configure a judge
or supply `--judge` if its stage uses `{judge}`. `--copy` and `--no-copy`
conflict; `--no-copy` overrides configured clipboard copying.

`--profile`, `--judge` or `--events` with source copy are usage errors
(2). Unsupported problem kinds are refused (7); output-only file-set
submission and two-pass artifact testing are supported as described above.
On Windows, source copy works; stage mode is refused with status 10 before
anything is created (7 first for a configuration error).

| Status | Source copy | Stage mode |
|---|---|---|
| 0 | the version was published and is `current` | the same (the artifact test passed, or `--no-test`) |
| 1 | — | the artifact failed a test |
| 3 | — | the submit tool failed (`submit_failed`), or a build of the artifact test failed |
| 4 | — | the artifact test did not check every test (no answer, no tests) |
| 5 | — | a checker or validator failed, or invalid test data |
| 7 | configuration error, nothing to submit, unsupported kind | the same, and a declared tool version that does not match (`submit_version_mismatch`) |
| 8 | workspace error, lock busy, the version could not be published | the same |
| 9 | the version was published but `current` was not updated | the same |
| 10 | — | a program could not be run or observed reliably; Windows |
| 11 | `--json` output could not be written | `--json` or `--events` output could not be written |

Cancellation exits by the signal on Unix (status 6 otherwise). A version
already published stays published.

# Archiving

`cpf archive <problem>` prints a plan, in human form or with
`--json`. `--apply --cleanup keep` publishes a verified snapshot and reports
`exported` (0); the problem, selection, facts and history stay active and unchanged.
A plan whose problem belongs to an active contest also supports publication:
with another cleanup mode it reports `snapshot_only`, reason
`member_of_active_contest` (9). An uncertain publication is still committed and
reports `snapshot_only`, reason `snapshot_durability_uncertain` (9), with a
`durability_uncertain` warning.

Retirement and cleanup recovery support `trash`, `quarantine` and `delete`.
Trash files are bundled, sent to the OS trash and reconciled before any
fallback to quarantine. `--resume [<txn>]` inspects interrupted transactions;
`--resume [<txn>] --apply` continues their cleanup. `--close <txn>` plans
preservation of remaining subtrees; `--apply` moves them to quarantine and
closes the transaction. Problem and contest archives, their restore, and
listing and searching snapshots in archive roots are available (see
"Archived listing and search").

`--cleanup <mode>` accepts `trash`, `quarantine`, `delete` or `keep`
(default selected keep profile's cleanup, then `archive.cleanup`, then `trash`).
`--on-existing <mode>` accepts `error`, `reuse-identical` or `new`
(default configured `archive.on_existing`, otherwise `error`).
`--to` overrides the destination root; `--keep-profile` selects a configured
keep profile. The remaining archive defaults come from `[archive]`.

Network filesystems warn `network_root` and do not block publication;
network and cloud-synced roots are outside the storage guarantees (cloud sync
cannot be detected). Root arguments require absolute paths or `~/` (7).

The plan reports complete existing snapshots of the same identity directly
under the expanded layout, newest first, on stderr (also with `--json`, whose
schema has no existing-snapshot field). Invalid manifests are reported separately.
Apply checks existing snapshots again under the root lock: the default `error` policy refuses
`snapshot_exists` (8); `--on-existing new` publishes another snapshot;
`--on-existing reuse-identical` reuses the newest equivalent snapshot, rehashing
its payload and reporting `reused: true` without creating a snapshot.

```
cpf archive <target> [--to <dir>] [--keep-profile <name>] [--cleanup <mode>]
                     [--on-existing <mode>] [--apply [--plan <hash>]] [--json]
cpf archive --resume [<txn>] [--apply] [--json]
cpf archive --close <txn> [--apply]
cpf quarantine ls
cpf quarantine purge [<id>...] [--apply]
cpf restore <snapshot> [--into <dir>] [--partial] [--root <dir>]... [--json]
```

The plan describes a future verified **snapshot** in an archive root and
retirement from `problems/` (archive contract). `<target>` is a problem reference
(`.`, a name, an identity, `<contest>/<label>`) or `contest:<name>`. None
of these commands starts a program, runs a hook or uses the network; they
run the same on Linux, macOS and Windows.

**Plan, then apply.** Without `--apply`, `cpf archive` prints the plan.
It takes the workspace lock and performs ordinary leftover recovery;
otherwise it changes nothing. The human plan starts with `Archive plan for <problem> (dry run; nothing changed)`, summarizes `keeps`, `drops` and `then`, and ends with an `Apply with:` command. The JSON plan lists, per class
(`sources`, `tests:sample`, `tests:custom`, `tests:stress`, `stress`,
`notes`, `metadata`, `fetch`, `submit`, `other`; archive contract §3.3) the
files and bytes kept or discarded, the destination, whether the problem
will be retired and why not, what cleanup will do, and the plan hash
(archive contract §3.7). `--json` writes it as the `archive_plan`
document. Plans of unchanged inputs have the same binding hash.
`--apply --plan <hash>` compares a fresh plan before acquiring the archive-root
lock: a mismatch prints the fresh human plan on stderr and says `the archive plan changed; review the new plan and apply it again` (8),
with nothing written. Apply writes the `archive` JSON document; a refusal before
publication writes an `error` document. Human output names the snapshot and
outcome, including `Archived contest <name>` for a contest snapshot.

Publication copies and hashes kept files into root-local staging, then checks
all source names, kinds and sizes, including discarded entries. A changed file
that has not yet been copied or an added name aborts `source_changed` (8).
`problem.toml` in the snapshot gains `archived_at`; the manifest records its
source hash. Every file and the staged directories are flushed before exclusive
publication. An interrupted staging tree is removed at the next root-lock
acquisition; a published snapshot survives. Disk-full, permission and I/O failures
before publication return 8 and remove staging, leaving workspace content intact.

**Configuration** (`[archive]`, configuration contract §7.6): `roots`
(searched by `ls --archived`, `search` and `restore`), `default_root`,
`layout`, `contest_layout`, `keep`/`discard` classes, `cleanup` and
`on_existing`, and named profiles selected with `--keep-profile`.
`--to <dir>` replaces the destination root for one run; otherwise
`default_root`, then the first of `roots`, is used. The plan warns when
the destination is not in `roots`. No root from any source is a
configuration error (7). By default all classes except `submit` are kept;
`keep` opts submission data in, and `discard` names classes to omit.
Metadata, fetch history and unclassified `other` files are always kept.

**Retirement and cleanup.** The snapshot is complete and verified
before anything in the workspace changes. Then the problem directory is
renamed into `.cpforge/archive/<txn>/` and cleaned up by `--cleanup`
(archive contract §6):

- `trash` (default): to the OS trash (freedesktop trash or the macOS Trash
  through the system API); Windows uses quarantine instead. When the trash
  cannot be used safely, the files go to the quarantine;
- `quarantine`: to `.cpforge/quarantine/<txn>/`, kept until you purge it;
- `delete`: removed after a last check; the plan warns that bytes written
  later through a file already open are lost;
- `keep`: snapshot only (an export); the problem stays active.

On Linux, trash requires a writable home trash on the same mount as the
workspace, including the trash's `files/` directory. Otherwise cleanup uses
quarantine. On macOS, cleanup uses the in-process `NSFileManager` API.
On Windows, `trash` always acts as `quarantine`, under the archive contract's
fallback rule. The pinned shell backend cannot guarantee recycling: it can
report permanent deletion as success, including for a long bundle path on
a volume with an enabled bin.
A disabled bin or one too small for the bundle can also cause permanent
deletion. The Windows CI fixture records the dependency's behaviour on disposable
data; cpf never sends archive bundles to it.
A backend that copies instead of renaming can also lose writes made through
an already-open handle during its call. Quarantine preserves those writes.

A file that changed since the snapshot, or appeared after the plan, goes
to the quarantine in every mode, and under `delete` so do the files the plan
discards (archive contract §6.2). The problem stays in place (`snapshot_only`, status 9) when a
contest other than the one being archived lists it, or when something
changed between the plan and retirement. Archiving refuses while any job
of the workspace is running or a fetch of the problem is pending (8). An
existing snapshot at the destination is an error by default;
`--on-existing new` makes another, `reuse-identical` reuses an equivalent
one (§5.7).

`cpf archive contest:<name>` plans the members in `contest.toml` record order
(at most 256) and the contest tree. `{contest_id}` and a stored `{label}`
are available in member layouts; an absent label used by the layout refuses
the whole operation. Any member refusal prevents snapshot publication.

`--apply --cleanup keep` exports the contest and every member (0). The contest
snapshot first holds `intent.json`, `contest/` and an empty `members/`.
Each member snapshot is followed by its `members/<dir>.json` marker. The
contest's `manifest.json` is published last and is the completion marker;
the summary always retains `complete = false`. Rerunning the same contest
command resumes a matching incomplete intent, preserves valid marked member
snapshots and publishes missing members before completing the manifest. A
member published without its marker remains an orphan; the rerun publishes
another. Changed membership starts a separate contest snapshot.

Other cleanup modes retire members through separate transactions in record
order, then retire the contest directory. Members listed by another contest
stay active and report `member_of_active_contest` (exit 9). No `contest.toml`
is edited. An open contest run binds recovery to the original objects and
snapshots: rerunning the contest target or `--resume --apply` resumes it,
even after members have disappeared. Replaced members are left alone and
keep the contest directory active. Use the original contest target to resume
snapshot work before the completion manifest.
A complete contest snapshot follows `--on-existing`: `error` refuses,
`new` makes another, and `reuse-identical` requires equivalent contest and
member payloads.

**Finishing interrupted work.** `cpf archive --resume [<txn>]` shows unfinished
transactions and their unsettled items; `--apply` continues cleanup. Every
`cpf archive --apply` also recovers earlier transactions before planning its
target. A held transaction lease is skipped. Recovery settles recorded moves
by object identity, rechecks captured delete files, and reuses durable trash
results. Files that cannot be proved safe to delete are preserved or reported
as unsettled. Repeated recovery advances the transaction or reports the same
unsettled items. Completion returns 0; unfinished cleanup returns 9; an
unreadable workspace or no readable transaction on failure returns 8.

Other locked commands finish interrupted retirement and transaction teardown;
they do not run cleanup. Recovery never touches a file recreated at the old
mapped problem directory. `cpf fsck` reports open transactions.

`cpf archive --close <txn>` prints the remaining subtrees without moving them.
With `--apply`, it records closing intent, moves each remaining subtree to
`.cpforge/quarantine/<txn>/files/close/`, and publishes a quarantine record
including earlier unsettled items. It requires a free lease and works with a
malformed journal or incomplete retirement. Interrupted closes continue on
`--resume --apply` or another `--close <txn> --apply`. A missing or replaced
object keeps the close incomplete; existing destinations are never replaced.

**Quarantine.** `cpf quarantine ls` reads without taking the workspace lock or
running recovery. It lists entries in id order, with state (`ready`, `pending`,
`record_missing`, `malformed`, `unreadable` or `too_new`), creation time, age in
whole days, origin identity and snapshot, item and byte counts, and unsettled
count. Unavailable record fields are shown as `?`. A missing record is `pending`
while its archive transaction exists, otherwise `record_missing`.

`cpf quarantine purge` plans removal of the named ids, or without ids every
ready entry at least `archive.quarantine.retention_days` old (integer 0–36 500,
default 30). The boundary is exact in milliseconds: age must be at least
`retention_days × 86 400 000`. Zero selects every ready entry whose creation
time is not in the future. Named ids bypass retention; malformed, unreadable
and missing records require an explicit id. Newer-schema records are preserved
and refused even by id. An entry belonging to an unfinished transaction is
never selected (8 when named), including when its record was already published.
Plans only read; nothing is ever purged automatically.

`--apply` takes the workspace lock, runs ordinary recovery, re-evaluates the
selection, and renames each selected directory to `.purge-<id>`. It then releases
the lock and deletes through the no-follow walker. Links and junctions do not
expose their targets to deletion. The next locked operation finishes interrupted
purges; listing does not. An entry already gone is success; a selected entry
that could not be renamed or fully deleted gives exit 9.

Both commands print human-readable lines, one per entry. Listing includes the
id and the fields above; a purge plan prefixes each selected entry with
`would remove`, and `--apply` reports `removed` or `failed` with an explanation.
Text is escaped to keep each entry on one line. Neither command accepts
`--json` (exit 2).

**Restore.** `cpf restore <snapshot>` accepts a snapshot id or a path to a
snapshot directory. An id is searched in `archive.roots`; explicit `--root`
arguments narrow the search to those roots. The same id in several roots is
refused with their paths. Lookup checks root markers and traverses without
following links, up to eight layout segments and 100,000 filesystem actions,
with a 64 MiB summary-read allowance. A direct snapshot path needs no root
marker and loads no configuration, so it also works when configuration is
unreadable. Its last component must be a snapshot id.
Restore still refuses APFS snapshots whose expanded layout makes the full
snapshot path exceed the OS path limit; long paths inside the payload are
opened component by component.

Restore validates the manifest before writing, then verifies each copied file's
type, size and SHA-256 using no-follow opens. It reports links, special files
and extra entries without reading them. Staged `problem.toml` and `tests.toml`
are validated before publication. The problem is published at the location mapped from its restored identity
under the destination workspace layout; `<dir>` remains a key
and fetch history under `.cpforge/fetch/<dir>`, without overwriting an existing
destination. Restore needs no `--apply`, runs no hooks, leaves selection alone
and keeps the snapshot. `--json` writes one `restore` document; refusals write
an `error` document with command `restore`.

`--into <dir>` (alias `--as`) takes an Identifier and restores a copy as
`local:<dir>`. Local names allow 60 bytes in site layout and 64 in flat.
Only the identity and, when absent, `origin` are edited in `problem.toml`;
comments, other fields, relative catalog paths and stress ids are preserved.
An existing `origin` is kept, including across successive copies. Fetch
history is omitted with `fetch_history_not_restored`. Submission versions,
facts, job directories and discarded content are not restored. Retained
submission data produces `submit_not_restored`. External programs and paths
are reported as data: full paths have an existence check, while programs and
truncated summaries have `exists: null`.

A matching destination prints `already restored; nothing changed` (0); the
JSON finding remains `already_restored`. Contest results include
`Restored contest <name>`. Later fetch history
records of the same identity are allowed; `status.toml` may have changed or
be malformed. Missing or changed snapshot history records, a fetch journal,
foreign history or other destination contents refuse restore (8). A problem
published without its history gives 9; rerunning the same snapshot completes
history without rewriting the problem. After interruption, any locked command
rolls back unpublished staging or completes history by the recorded directory
identities. A conflicting history directory is preserved and reported.

Publication checks every structural ancestor and freshly checks destination
name collisions immediately before a no-clobber rename. A link swap before
that check is refused. As with other workspace writes, a structural ancestor
swapped between the final check and rename is outside the guarantee; this is
path-based containment. A read-only destination parent fails with the OS error.

Contest restore verifies every member against the contest manifest and checks
all destinations before publishing any member. Members restore in record order,
each with its own transaction; the contest directory is published last. Reruns
skip matching restored members and complete any pending history. A missing
contest manifest is `incomplete` (8) unless `--partial`: marked members restore,
then the contest directory, with missing members reported as dangling references.
The contest payload must match the complete manifest or, for `--partial`, the
intent's planned members and labels. `--into` with a contest snapshot is a usage
error (2), before taking the workspace lock. A problem snapshot recording
contest membership requires `--partial`.

The global `--problem` flag is rejected by these commands (2).

| Status | Meaning |
|---|---|
| 0 | done: the plan shown; the problem retired with cleanup complete, exported, or reused; every transaction touched by `--resume` or `--close` complete; restored or already restored; purged or nothing to purge |
| 2 | invalid arguments: `--plan` without `--apply`; `--resume` or `--close` with a target or with `--to`, `--keep-profile`, `--cleanup`, `--on-existing`; `--json` with `--close` or either quarantine subcommand; `--into` with a contest snapshot |
| 7 | configuration error: no archive root, an invalid `[archive]` table, an unknown `--keep-profile`; for `restore` by id, configuration that cannot be read |
| 8 | refused with nothing written: a running job, a pending fetch, an unfinished transaction of the problem, invalid records, an existing snapshot, a changed plan, an unknown, ambiguous or invalid snapshot, an incomplete contest snapshot without `--partial`, a destination that exists, a pending quarantine entry named, invalid quarantine retention configuration; lock or enumeration failure |
| 9 | the snapshot is committed but the problem was not retired (`snapshot_only`) or its cleanup is incomplete; a transaction left incomplete by `--resume` or `--close`; a problem restored without its fetch history; a purge that left a selected entry |
| 11 | `--json` output could not be written |

Besides usage errors (2), per form (report contract §5.5): `cpf archive <target>` without `--apply`
exits 0, 7, 8 or 11, with `--apply` also 9; `cpf archive --resume` (with or
without `--apply`) 0, 8, 9 or 11; `cpf archive --close` 0, 8 or 9 (archive
contract §5.4); `cpf restore` 0, 7, 8, 9 or 11; `cpf quarantine ls` 0 or 8;
`cpf quarantine purge` 0 or 8, and 9 with `--apply` when a selected entry
could not be renamed or deleted.

```sh
cpf archive . --cleanup keep                        # review the export plan
cpf archive . --cleanup keep --apply --plan 3f5c…    # apply exactly that plan
cpf archive contest:abc300 --cleanup keep --apply
cpf ls --archived --tag dp
cpf restore p-20261124T100000000Z-0123456789abcdef --into abc300a-again
cpf quarantine purge --apply
```

# Cleaning

```
cpf clean [--apply]
```

`cpf clean` lists what it would remove: every job directory under
`.cpforge/runs/` that no running cpf holds, leftovers of interrupted
removals, and `.cpforge/cache/` (which holds the page cache of `cpf fetch`;
the per-user request permit outside the workspace is never touched).
`cpf clean --apply` removes them, with per-key build-cache locks: it skips
pinned entries instead of removing the root around them (S §6.6). Jobs that are still running are kept,
including a running `cpf stress`, as are job directories written by a
newer cpf and ones whose records cannot be read (each is reported).

## Submission and fetch cleanup

Submission versions and stage-mode jobs are included in cleanup.
Running `cpf submit-prep` jobs are kept. Download areas left by an
interrupted `cpf fetch` are removed by the leftover cleanup that every
locking command performs (storage contract §5.8.3), `cpf clean` included.

It also lists and removes the submission versions that are no longer
current: in `.cpforge/submit/<problem>/`, every version that the
problem's `current` reference does not name and no managed submission link
targets. When the reference cannot be read, names a missing version, or a
managed submission link cannot be resolved, nothing of that problem is
removed (reported). Removing a job
directory of `cpf submit-prep` removes its captured sources and staged
output. Before removing a stage job, cleanup removes its external
artifact-test directory only when the job's valid record and the directory's
marker prove ownership. An unmarked external directory is kept and reported;
an unreadable or newer-schema external record keeps the job from pruning.

## Preserved files and exit status

Cleanup also removes unreferenced submission versions as described above.
The following are kept: the current submission of each problem, versions
targeted by managed submission links, run facts, fetch records
(`.cpforge/fetch/`), archive transactions and the quarantine
(`.cpforge/archive/`, `.cpforge/quarantine/`; see "Archiving"), saved stress
failures, notes, the job counter, `state.toml`, `tabs.toml`, the lock, and all problem and
contest files. Like every command that takes the workspace lock, both forms
first clean up temporary files left by an interrupted cpf.

| Status | Meaning |
|---|---|
| 0 | done (or nothing to remove) |
| 8 | outside a workspace, or the workspace lock or `.cpforge/runs/` is unusable |
| 9 | `--apply`: something selected could not be removed (it is retried next time) |

`cpf clean` starts no program and works the same on Linux, macOS and
Windows (on Windows, a directory with a file still open inside cannot be
renamed: it is kept and retried).

# Git ignore patterns

```
cpf gitignore [--write]
```

`cpf gitignore` prints the patterns for content cpf owns:

```gitignore
.cpforge/runs/
.cpforge/cache/
.cpforge/staging/
.cpforge/downloads/
.cpforge/submit/
.cpforge/archive/
.cpforge/quarantine/
.cpforge/tabs.toml
problems/**/submit
problems/**/submit.*
# optional: .cpforge/facts/
# optional: .cpforge/fetch/
# optional: problems/*/stress/failures/
```

Site layout additionally suggests `# optional: problems/*/*/stress/failures/`.

Run facts are optional: commit them to share "last completed run" results.
Fetch records are optional too: they record which test files were
downloaded; without them, another checkout treats those files as your own.
Saved stress failures are your work and may be worth committing, but they
can be large and hold programs built for one platform.

`cpf gitignore --write` keeps these lines in one block of `<root>/.gitignore`,
between the lines `# >>> cpforge` and `# <<< cpforge`. It creates the file if
there is none, appends the block if the file has no markers, and otherwise
replaces only the lines between the markers; every other byte of the file is
kept. It refuses, changing nothing, when the markers are incomplete,
duplicated or reversed, when `.gitignore` is a link, not a regular file or has
several hard links, or when the file changes while cpf is updating it. It exits
0 on success and 8 when it refuses.

# Adopt and ignore files

```
cpf [--problem <ref>] adopt <path>
cpf ignore <pattern>
```

`cpf adopt notes.txt` adds an existing regular file to `[files] user` in the
selected problem's `problem.toml`. The path is relative to the **problem
directory**, even when invoked from the workspace root or a subdirectory.
It must use portable path components, with no `.` or `..`, absolute path,
link component or spelling collision. Files already registered as sources,
support files, solution files or tests are refused, as are files already
tracked as created by cpf. Repeating adoption of an adopted file succeeds
without rewriting the record. Adoption changes metadata only; file contents
stay intact. The record edit takes the workspace lock and preserves comments
and unknown fields, with a final check for concurrent editor changes.

`cpf ignore '*.swp'` validates the pattern and prints:

```toml
[workspace]
ignore = ["*.swp"]
```

Add the pattern to `[workspace] ignore` in `cpforge.toml`, or in your user
configuration. Merge it into an existing array rather than duplicating the
workspace table. The workspace array replaces the user configuration's array.
The command only prints a suggestion; repeated calls produce the same output
and never rewrite configuration or create a lock file.

Patterns match problem-relative paths with `/` separators. `*` matches
characters within one component, `?` matches one character, and `**` as an
entire component matches zero or more components. A pattern without `/`
matches the final component at any depth; a pattern with `/` starts at the
problem directory (`scratch/**`, for example). Empty patterns, leading or
trailing `/`, empty or dot components, partial `**` components, NUL, `!`,
`[`, `]` and backslashes are invalid. Matching is exact on Linux and ignores
ASCII case on Windows and macOS. Ignore hides untracked files from status;
it does not change provenance or permit deletion.

Both commands exit 0 on success and 8 on workspace, validation or storage
failure. Neither accepts `--json` or `--events`.

# Check workspace records

```
cpf fsck [--apply]
```

`cpf fsck` takes the workspace lock and reports dangling contest references,
problem directories without `problem.toml`, record schema/classification
problems, overlapping provenance, invalid `[files]` entries, orphan facts,
facts for unknown targets, unexpected entries in reserved trees and the
state of the admission sequence (`.cpforge/job-seq`). It also warns about
missing targets in `.cpforge/tabs.toml`, suggesting `cpf tabs rm <n>`;
`--apply` preserves all tabs. Malformed or unknown-version tab records are
reported and kept; `cpf tabs clear` explicitly replaces them. Invalid file provenance
is reported and ignored by status as well. Broken or newer-format problem
metadata does not establish that the problem was deleted.

With `--apply`, cpf can:

- remove references to absent problems from valid contest records, preserving
  the order, labels, comments and unknown fields of surviving entries;
- remove valid or malformed fact files belonging to absent problems, leaving
  newer-format and unreadable facts intact; facts for unknown targets of
  existing problems are only reported;
- replace a missing or malformed admission sequence with a fresh epoch and
  counter zero, after probing every directory in `runs/`, including
  interrupted reclamations and newer-format jobs. A held or unprobeable lease
  refuses sequence repair and lists the blocking jobs. Unreadable and
  newer-format sequences are preserved.

Only record repairs are performed. User files, run directories, cache
contents and `.cpforge/lock` are preserved; no process id or file age is used
to decide whether a lock is abandoned. Both modes perform the normal locked
operation's leftover recovery: abandoned staging contents and reserved
`.cpf-tmp-` files in metadata recovery locations are removed before inspection.
Empty orphan fact directories are left in place. Sequence repair is checked
before other repairs, so a blocking lease prevents that invocation's repairs.
Individual record repairs are atomic; the whole repair set is not one transaction.

Findings, including findings that cannot be repaired, exit 0. Lock refusal,
a failed repair or an operational storage failure exits 8. This command has
human-readable output only; `--json` and `--events` are rejected.

# Exit statuses

Every `cpf` command exits with one of these statuses (report contract
§5.1). Each code has one meaning on every command; the sections above say
which codes each command can return. When several conditions hold, the
status is that of the first row of report contract §5.2 that applies:
usage, a forced exit, an internal error, an output failure, cancellation,
then configuration, workspace, partial, site, infrastructure, build,
judging, solution failure, not verified, success.

| Status | Name | Meaning | Returned by |
|---|---|---|---|
| 0 | success | the command did what was asked | every implemented command |
| 1 | failed | playback bytes/termination/judge differed, termination was unknown or playback stalled, submitted output rejected, or the solution or a program failed (wrong answer, presentation error, wall/CPU time limit, output limit, memory limit, runtime error, a score below the full scale) | `test`, `interactor-test`, `run`, `cmd`, `stress`, `submit-prep` (stage) |
| 2 | usage | invalid arguments (including an unknown workflow status) or a rejected combination; nothing was started (except a refused `cpf fetch` contest or section selection, refused after its one listing request) | every command |
| 3 | build_failed | a build failed, or the submission tool failed | `build`, `test`, `interactor-test`, `run`, `cmd`, `stress`, `submit-prep` (stage) |
| 4 | not_verified | nothing failed, but not everything was checked (no answer, a judge's cleanup not verified, no tests, no iteration) | `test`, `interactor-test`, `stress`, `submit-prep` (stage) |
| 5 | checker_failed | judging could not decide: a checker, validator, bridge, generator or brute failed, or invalid test data | `test`, `interactor-test`, `stress`, `submit-prep` (stage) |
| 6 | cancelled | cancelled on Windows, or through the API; on Unix cpf exits by the signal instead (a shell shows 130 or 143) | job commands, `fetch`, `search`, `ls --archived`, `submit-prep` |
| 7 | config | configuration or plan error, an unsupported problem kind, a missing context, a submission tool of another version | most commands |
| 8 | workspace | outside a workspace, a selection error, an unreadable record, lock busy, a storage failure, a refusal with nothing written; an approved placeholder could not be created | every workspace command |
| 9 | partial | part of the work is committed and the rest is not, or the existing state was kept where an update conflicted; rerunning, or resolving what is reported, continues; a problem that failed at the site was created as a placeholder (`--create-on-failure` or approval) | `add`, `test add`, `clean --apply`, `fetch`, `archive`, `restore`, `quarantine purge --apply`, `submit-prep` |
| 10 | infrastructure | output-only capture I/O failed, or a program could not be run or observed reliably, or its resources released; an editor failed; job execution on Windows | `build`, `test`, `interactor-test`, `run`, `cmd`, `stress`, `submit-prep` (stage), `edit` |
| 11 | delivery | the requested `--json` or `--events` output could not be written | commands with `--json` or `--events` |
| 12 | site | `cpf fetch`: the site refused or failed, the network failed, or an offline fetch found no cached page (and no placeholder was created) | `fetch` |
| 70 | internal | a bug in cpf, detected and reported | every command |

Codes 13–63 are reserved for later features. cpf never chooses 126, 127
or a code of 128 or more: on Unix those mean the command was killed by
the signal shown (128 + signal number).
