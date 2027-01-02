# Fetch problems

Fetch a problem's samples into your workspace:

```sh
cpf fetch https://cses.fi/problemset/task/1068
```

![A problem fetched by URL](images/generated/fetch.svg)

In `cpf ui`, choose **Actions → Fetch problems** on the Workspace screen and paste the
URL, or pick a saved HTML file ([Fetch problems](terminal.md#fetch-problems)).

## What was created

The problem lives in `problems/cses/1068/` with the default site layout.
`problem.toml` records its URL, title and published limits. The `tests/`
directory holds samples; `tests.toml` registers them in the test catalog.
Read the statement in your browser, then use `cpf switch cses:1068` to select it.
Write your solution before running [the tests](testing.md).

For Codeforces, USACO and infoarena file-I/O problems, fetch records the site's names
under `[config]` in the new `problem.toml`, for example:

```toml
[config]
io = { input = "paint.in", output = "paint.out" }
```

A standard input or output side is omitted. `cpf test` then uses these files
automatically. Invalid or colliding names are refused before creation.

Informatics problem URLs (`informatics.msk.ru/mod/statements/view.php?chapterid=<n>`
or `view3.php?chapterid=<n>`) fetch samples and metadata through the public JSON
API. Requests are spaced 10 seconds apart. Saved HTML is unsupported because
the Moodle page is a shell; refetch online or from the offline API cache.

## Receive from your browser

Install [Competitive Companion](https://github.com/jmerle/competitive-companion#installation),
then start its receiver inside your workspace:

```sh
cpf listen --once --switch
```

Click the extension's plus button on a problem or contest page. Known URLs
use the same identities and paths as `cpf fetch`; other problems get local
names. Samples, title and limits come directly from the browser, without
network requests. Existing problems follow fetch's refetch rules, preserving
edited samples. Batches do not create workspace contests.

The default loopback port is 27121. If it is busy, try `--port 10043`.
Without `--once`, the receiver continues until Ctrl-C. `--switch` selects the
last problem, and `--json` or `--events` provides machine output.
File I/O is supported; regex input warns and leaves I/O unset. Interactive
problems need a configured interactor and their sent tests are dropped.
Only extension or absent Origins and loopback Host headers are accepted;
requests need JSON and a Content-Length, with a 32 MiB body cap.
Refresh the UI Problems screen to see new problems.

## Find a contest

Open the contest picker in your terminal:

```sh
cpf contests codeforces --upcoming
cpf contests atcoder --running --upcoming
cpf contests atcoder --past -q 'title:beginner start:2026-01-01..2026-12-31'
cpf contests codeforces --gym
```

The full-screen picker shows phases, local start times and durations, with
running contests first. Type a query to filter; arrows, PageUp/PageDown and
Home/End move the cursor. Invalid queries show a column and keep the previous
rows. Enter opens a contest's tasks; upcoming contests without tasks show a
message. Esc quits without fetching.

All tasks start selected. Press Tab for list focus, then Space to toggle a
task, `a` to select all, or `n` to select none. Tab returns to query focus;
plain words search labels and titles. In query focus, printable keys always
type (including `j`/`k` and Space); arrows navigate in either focus. Enter
fetches selected tasks and displays the usual progress/results. Press any key
after completion to exit. Esc returns to the contest list with your query and
cursor preserved. Use `--switch` to select the first fetched problem, or
`--no-switch` to override `fetch.switch`.

AtCoder loads older contests in the background as you reach the last ended
row. With no matches, Enter on `search older contests` searches successive
archive pages until a match or the end. In contest list focus, `r` refreshes
and `q` quits; Ctrl-R refreshes from either focus. Rebind actions in user
`[ui.keys.contests]` / `[ui.keys.tasks]` tables.

Piping output keeps the plain table; `--json` includes canonical contest URLs
for scripts and `cpf fetch`. You can browse outside a workspace, but fetching
requires opening one (`cpf init`).

<!-- Real-run capture recipes: images/generated/contests-picker.svg and
images/generated/contests-tasks.svg. Render with the updated fixture binary
before enabling these images; local Rust compilation was excluded for W4e. -->

The index lives in your user cache and also works outside a workspace. Ended
contests stay there permanently. Current listings refresh after six hours;
`--refresh` forces a check and `--offline` reads the index without a request.
Set `[contests] refresh_hours = 0` in user or workspace configuration to refresh
only when requested. AtCoder `--past` walks its archive and saves progress
between calls; a large archive may take several calls under the request budget.

## Contests and selection

Fetch a contest URL and select a task label:

```sh
cpf fetch https://atcoder.jp/contests/abc086 --only A
```

![One selected contest task is fetched](images/generated/fetch-contest.svg)

cpf creates a contest record containing the committed members. Use
`cpf switch atcoder-abc086/A` to select the fetched task. Contest fetching can
partly succeed; read each result before retrying.

| Option | Effect |
|---|---|
| `--only LABEL` | Fetch that contest label; repeat to select more tasks. |
| `--all-in-section` | Fetch the CSES problemset section containing a task URL. |

ABC086 contains A Product, B 1 21, C Traveling and D Checker, each with
a 2 sec time limit and 256 MiB memory limit. This example fetches only A;
repeat `--only` to select more tasks.

## Refetch and revisions

Refetch keeps your `[config]` unchanged. If the site's I/O differs from the
current declaration, `file_io_changed` shows both and asks you to set
`[config] io` in `problem.toml`. This also applies when a placeholder is filled
for the first time, and separately to every contest member.


Refetch the selected problem and inspect its fetch history:

```sh
cpf fetch .
cpf fetch --history
```

New samples create revisions. User tests remain. Edited local samples can
conflict with an update; inspect the reported revisions before resolving them.
Use `--disable-removed` to disable samples missing from the latest fetch.

## Placeholders

Allow a problem record even when a supported fetch fails:

```sh
cpf fetch https://cses.fi/problemset/task/1068 --offline --create-on-failure
```

With an empty cache, this creates a placeholder without samples. Exit 9 means
partial work: the record exists, but the fetch failed. A terminal prompt can
also ask for approval. Add tests yourself and refetch later.
`--create-on-failure` cannot be combined with `--from-html`.

## Offline and the HTTP cache

Reparse cached pages without making requests:

```sh
cpf fetch . --offline
```

An empty cache prints “this page is not in the cache and --offline is set;
run again without --offline.” (`offline_miss` in JSON). The disposable HTTP cache lives under
`.cpforge/cache/http/`. Fetch online to populate it; saved HTML does not do so.

## Cooldowns and challenges

Online requests observe per-host spacing, retry budgets and shared cooldowns.
For `challenge`, `rate_limited` or a retry time, wait as directed or save the
page in your browser. Repeated retries do not bypass a cooldown.
Do not put passwords or session cookies in URLs or configuration.

## Sites that block automated requests

Save a problem page in your browser when the site blocks automated requests:

1. Open the problem and complete any challenge.
2. Choose **Save as → Web page, HTML only**. Save it as `saved.html`.
3. Check that the file contains the statement and samples, not a login page.
4. Pass the original problem URL with the saved file:

```sh
cpf fetch https://cses.fi/problemset/task/1068 --from-html saved.html
```

The image uses a synthetic saved page for Weird Algorithm with the same
title, limits and sample as the live problem.

![Samples parsed from a saved demo page](images/generated/fetch-from-html.svg)

cpf publishes the problem and samples without an HTTP request. This path
uses no HTTP cache, permit or cooldown. Supply one problem and one page.
A saved challenge or login page still fails. Browser saving can change
markup; `unrecognized` means required structure is missing.

Saved pages work for Acepta el Reto, acmp, Algotester, AtCoder, Baekjoon,
Codeforces public/gym, CSES, DMOJ, Dotcpp, EOJ, HackerEarth practice problems,
HackerRank practice challenges, HUSC, infoarena, Jutge, Kattis, KOI Study,
laptrinhonline.club, Luogu, MatCom Grader, MCPT, NTHU OJ, NTUCPC, NZOI
Training, POJ, Project Euler, Quera, SPOJ, Timus, TIOJ, Toph, USACO and
yukicoder.
Other adapters refuse `--from-html`.

Next, [test the samples](testing.md). The
[fetch reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#fetching-problems)
covers revisions, failure classes and cache behavior.

## Supported sites

This table comes from the CLI registry and public synthetic parser cases.
The URL examples make no requests when the book builds. See the
[sites contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/sites.md)
for aliases and supported id forms.

{{#include sites-table.md}}

POJ is fetched over plain HTTP (`http://poj.org/problem?id=1000`). Its pages
travel unencrypted and can be read or altered in transit. They are untrusted
input like every response; no scraped value becomes a judging setting, so
the exposure is the page content itself. Every other fetching adapter uses HTTPS.

HackerRank practice challenges support fetching and saved HTML at
`https://www.hackerrank.com/challenges/<slug>/problem`. Limits are unavailable.
For annotated STDIN/Function samples, cpf extracts the STDIN column. Assignment
samples such as `a = 2` publish without samples and warn `samples_unparsed`.
Contest challenges retain `unsupported{no_parser}`. Fetch uses one canonical
page GET; HackerRank is excluded from unattended live smoke.

HackerEarth practice pages support both fetching and saved HTML. A legacy
`/problem/<k>/<slug>/` URL may redirect to its current practice category;
cpf keeps the canonical URL and records the final page URL in provenance.
HackerEarth challenge problems still require a contest context and report
`unsupported{no_parser}`.
