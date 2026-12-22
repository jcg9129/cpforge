# Fetch problems

Bring a problem's samples into your workspace. For an online problem, pass
its URL. For a site that blocks automated requests, save the page yourself:

1. Open the problem in your browser. Complete any challenge there.
2. Choose **Save as → Web page, HTML only**. Save it as `saved.html`.
3. Check that the file contains the statement and samples, not a login page.
4. Pass the original problem URL and the saved file to cpf.

Try the synthetic page from [quick start](quick-start.md):

```sh
cpf fetch https://cses.fi/problemset/task/1 --from-html saved.html
```

![Samples parsed from a saved synthetic page](images/generated/fetch.svg)

You see that cpf parsed a saved page. This path sends no HTTP request and
uses no HTTP cache, permit or cooldown. It publishes the same problem records
and samples as a normal fetch. For your own online task, for example, use
`cpf fetch https://cses.fi/problemset/task/1068` without `--from-html`.
Read the statement in your browser before you write a solution.

Saved pages work for AtCoder, CSES, Codeforces public/gym, Kattis, yukicoder,
DMOJ, Timus, acmp, Project Euler, USACO, Luogu, Baekjoon, SPOJ and TIOJ.
Other adapters refuse `--from-html`. Supply one problem and one page.
A saved challenge or login page still fails. Browser saving can change
markup; `unrecognized` means cpf cannot find the required structure.

The table is generated from the CLI's site registry and public synthetic
parser cases. These examples show accepted URL forms; they make no requests
when the book builds. See the
[sites contract](https://github.com/jcg9129/cpforge/blob/main/docs/contracts/sites.md)
for all aliases and supported id forms.

{{#include sites-table.md}}

For a contest, use its contest URL. Limit the selection with labels, for
example `cpf fetch https://atcoder.jp/contests/abc400 --only A --only B`.
You get a contest record containing the committed members. Use its
`<contest>/<label>` reference with `switch`. Contest fetching can partly
succeed; read every result before you retry. CSES also supports problemset
sections; their bulk selection needs `--all-in-section`.

To refetch the selected problem, use `cpf fetch .`. Use `cpf fetch --history`
to inspect its fetch history. New samples create revisions; user tests remain.
Edited local samples can conflict with the update. Read the reported revision
and conflict details before you resolve them. Use `--disable-removed` only
when you want samples missing from a refetch disabled in the catalog.

If a supported fetch fails, `--create-on-failure` authorises a placeholder.
For example, `cpf fetch https://cses.fi/problemset/task/1068 --offline
--create-on-failure` can create one when the cache is empty. A terminal prompt
can also ask for approval. Exit 9 means partial work: the placeholder exists,
but no successful fetch happened. Add tests yourself and refetch later.
This flag cannot be combined with `--from-html`.

`--offline` reparses cached responses without network access. A saved page
does not populate that HTTP cache. An empty cache gives `offline_miss`.
The HTTP cache lives under `.cpforge/cache/http/`; it is disposable.
Online requests observe per-host spacing, retry budgets and shared cooldowns.
If you see `challenge`, `rate_limited` or a retry time, wait as directed or
use the browser-save path. Repeated retries do not bypass a cooldown.
Do not put passwords or session cookies in URLs or configuration.

Next, [test the fetched samples](testing.md). The
[fetch command reference](https://github.com/jcg9129/cpforge/blob/main/docs/commands.md#fetching-problems)
explains revisions, failure classes and cache behavior in detail.
