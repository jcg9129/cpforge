# Sites and HTTP contract

Status: v1. Normative for the `http` and `sites` modules and the
site-fixture CI job. It covers the HTTP client and its configuration, the
request dispatcher, the cross-process request permit and cooldown, the
response cache, the canonical sample bytes, the AtCoder, CSES, Codeforces, Kattis, yukicoder, DMOJ, laptrinhonline.club, MCPT, HUSC, Timus, POJ, HackerRank practice, HackerEarth practice, Algotester, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, USACO, QOJ, Universal Cup, UOJ, AOJ, LibreOJ, Luogu, Quera, Szkopuł, Baekjoon, SPOJ, Eolymp, oj.uz, TIOJ, NTUCPC, NTHU OJ, NZOI Training, Toph, MatCom Online Grader, CodeChef, ZeroJudge, Informatics, acmp, Library Checker and Project Euler adapters,
recognised sites without parsers (§8.26), bulk selections and the fixture
corpus with its private delivery. It ends
where storage §5.8 starts: an adapter result (storage §5.8.1) or a
classified failure.

Related: design §2, §4.1, §6.3, §7, §10; `storage.md` §1, §2.1, §3, §4.5,
§5.8 (fetch transaction); `config.md` §1.1; `report.md` §5;
`../compare-spec.md` (what comparators do with the bytes published here).

MUST / MUST NOT / never are requirements. Numbers are *fixed* (not
configurable) unless this contract names a configuration key.

## 1. Scope and principles

- **Courtesy, not permission.** The rules below are a courtesy policy. They
  are not a claim that a site permits automated access.
- **No login.** cpf sends no credentials, no cookies (no cookie store),
  no `Authorization` or `Proxy-Authorization` header, never requests a URL
  with userinfo, refuses proxies configured with credentials (§2.2, §3.1),
  and runs no script from a page. A page that
  needs a login is classified `auth_required` (§8.3).
- **HTTPS only, except adapters that declare plain HTTP.** POJ (§8.32) is
  the only exception, for exact host `poj.org`. `GET` except the read-only
  LibreOJ POST (§3.1, §8.16), to the hosts of an adapter. POJ pages travel
  unencrypted and can be read or altered in transit. They are untrusted input
  like every response; no scraped value becomes a judging setting, so the
  exposure is the page content itself.
- **Self-contained.** No external process, browser, helper or daemon takes
  part in fetching (design §2).
- **Untrusted input.** Every response byte is untrusted. Scraped data never
  becomes an executable command, a trusted checker or interactor path, a
  comparator, a local limit or any other judging setting. A tolerance or
  "any valid answer" statement is reported as a hint only (§8.2). Published
  judge limits go only into `problem.toml` tool fields (storage §5.8.2).
- **Capabilities per response** (design §7). Availability of each field,
  the statement language and the kind are decided for each response, never
  assumed for a site.
- **Assets**: Library Checker downloads its versioned public `checker.cpp`
  (§8.10), and oj.uz saves its first attachment ZIP unchanged (§8.25).
  QOJ (§8.14), Universal Cup (§8.21) and UOJ (§8.17) read ZIP samples only.
  PDF statements are never requested or parsed. Other attachments, interactors
  and images are never downloaded. A downloaded asset is only a file;
  fetch never configures a judging role, build or grader.

## 2. Client and dependencies

### 2.1 Dependency configuration

| Crate | Requirement | Configuration |
|---|---|---|
| `reqwest` | `=0.13.5` | `default-features = false`, features `rustls-no-provider`, `system-proxy` only |
| `rustls` (direct) | `0.23`, exact version pinned with the client | `default-features = false`, features `std`, `tls12`, `ring` |
| `rustls-platform-verifier` | `0.7`, exact version pinned with the client | default features |
| `html5ever` (HTML5 parser; cpf walks the DOM with its own tree sink, no CSS selector engine) | exact version pinned with the client | — |
| `flate2` | exact version pinned with the client | `default-features = false`, feature `rust_backend` |

- **Verified** against the published manifests: the `reqwest` 0.13.5
  features `rustls-no-provider` and `system-proxy`, and that
  `rustls-no-provider` turns off the `hyper-rustls` default features;
  `rustls` 0.23 has `std`, `tls12`, `ring`, and its default set contains
  `aws_lc_rs` and `prefer-post-quantum`, which itself enables `aws_lc_rs`, so
  no crate in the graph may enable either; `rustls-platform-verifier` 0.7.1
  depends on `rustls` with `default-features = false, features = ["std"]`
  and declares `rust-version = "1.85"`; `hyper-rustls` 0.27.10 declares
  1.85.
- **Still to be verified on the locked graph** when the client is added:
  that `default-features = false` removes `http2`, `charset`, the default
  TLS provider and every decompression feature; the builder method names of
  §2.2; and that the system proxy sources of `system-proxy` (macOS dynamic
  store, Windows registry) yield host and port only, never credentials. If
  any can carry credentials, `system-proxy` is dropped and only the
  environment proxies of §2.2 are used. A renamed method is corrected here,
  with the same intent, before the client is integrated.
- **Graph checks** (CI on the locked graph, every release target):
  `cargo tree -e features -i aws-lc-rs` and `-i aws-lc-sys` find nothing;
  no `reqwest` feature named `gzip`, `brotli`, `zstd`, `deflate`, `http2` or
  `charset` is enabled; no `brotli` or `brotli-decompressor` crate is in the
  graph; MSRV 1.85 builds the graph for Linux, macOS and Windows targets.
- Ring avoids the aws-lc build path; it still compiles C and assembly, so a
  C toolchain remains a build requirement.
- **No Brotli.** cpf offers only `gzip`: a Brotli decoder keeps a history
  window of up to 16 MiB plus tables that limiting its output does not
  bound, and page sizes do not need it.

### 2.2 Client builder

One HTTPS `reqwest::Client` per process, built with:

- the `rustls::ClientConfig` built by cpf (ring provider installed
  explicitly, TLS 1.2 and 1.3, certificate verification by
  `rustls-platform-verifier`, ALPN `http/1.1` only), passed as a
  preconfigured TLS backend;
- redirects off (`redirect::Policy::none()`); the client's retry policy
  off; no connection reuse (`pool_max_idle_per_host(0)`), so hyper never
  replays a request on a stale pooled connection; HTTP/1.1 only;
- `https_only(true)`; connect timeout 10 s (§3.4); no client-level total
  timeout (the dispatcher bounds each attempt, §3.4);
- no cookie store, no default headers other than those of §3.1.

A separate POJ plain-HTTP client has the same headers, timeouts, HTTP/1.1,
redirect/retry/pooling and credential/cookie restrictions, and no system proxy
discovery. It refuses any scheme other than `http` and any host other than
`poj.org` (default port 80). The HTTPS client retains `https_only(true)` and
its `https_only` refusal. Each adapter declares its scheme on its host entry;
the dispatcher selects the client from that declaration and rechecks scheme,
exact host, default port and userinfo before every send. POJ's allowed HTTPS
upgrade uses the HTTPS client; no other adapter can send plain HTTP.

**Proxies, without credentials.** Before the first connection each client
snapshots `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, `all_proxy`, `HTTP_PROXY`,
`http_proxy`, plus `NO_PROXY` / `no_proxy`. For HTTPS select the first non-empty
of `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, `all_proxy` (unchanged). For POJ
plain HTTP select the first non-empty of `http_proxy`, `HTTP_PROXY`, `ALL_PROXY`,
`all_proxy`. HTTP-only variables do not route HTTPS, and HTTPS-only variables
do not route HTTP. All six proxy values are checked: `@` anywhere, even in an
overridden value or with `NO_PROXY=*`, gives `network{proxy_credentials}` before
connecting. Non-Unicode values and a selected malformed proxy give
`network{proxy}`. No system proxy discovery. Upper-case `NO_PROXY` takes
precedence when present, including empty, otherwise `no_proxy`; the selected
value uses reqwest's usual bypass matching for both clients. cpf never sends
`Proxy-Authorization`; proxy `407` is `network{proxy}` (§5). The permit (§4)
governs the origin host; proxy `CONNECT` belongs to the same wire request.

Consequence: one dispatcher call of the client writes at most one HTTP
request. It may first open a connection: each call of the client's
connector that is not served from its pool is one **connection attempt**
(hyper's connector may try several resolved addresses inside one call;
those are not observable through the pinned client and count once),
counted separately (§3.1) and never a second request.

Trust: the operating system store through the platform verifier; no
bundled root set. On Linux a host without CA certificates fails TLS
(`network{tls}`). Tests add a test root only through the `http-test-hooks`
feature (§10.1).

## 3. Dispatcher

### 3.1 Requests

Both transport clients use these headers and request rules. HTTPS proxy order
is `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY`, `all_proxy`; POJ plain HTTP order
is `http_proxy`, `HTTP_PROXY`, `ALL_PROXY`, `all_proxy` (first non-empty).
The common credential refusals and `NO_PROXY` rule are specified in §2.2.

- Every wire request is made by the dispatcher, never by an adapter.
  Adapters ask for a URL and receive a response (§3.5) or a classified
  failure.
- `GET` is the only method for every adapter except LibreOJ (§8.16).
  Its one read-only `POST` has a fixed API URL and JSON body derived only
  from the validated identity, never from response data or user-supplied JSON.
  It follows no redirects and uses the same permit, courtesy and budget rules.
- A **wire request** is one HTTP request written to a connection; the
  permit, spacing and budget count wire requests. **Connection attempts**
  (connector calls, §2.2; through a proxy, the connect to the proxy) are counted in the transport
  log and the `fetch` document but never spaced or budgeted separately.
- Headers sent, exactly: `Host`; `User-Agent: cpforge/<version>`;
  `Accept: text/html`; `Accept-Encoding: gzip`; on a conditional request
  `If-None-Match` and/or `If-Modified-Since` (§6). LibreOJ POST also sends
  `Content-Type: application/json` and the body's `Content-Length`. Szkopuł (§8.20) also sends a fixed
  `Accept-Language: pl` or `Accept-Language: en` per logical request,
  preserved across redirects, retries and cache validation. Nothing else; never
  `Authorization`, `Proxy-Authorization` or `Cookie`.
- **No userinfo.** A URL with userinfo is never requested: from `resolve`
  → `unsupported{userinfo}`; as a redirect target → §3.2.
- A **logical request** is one adapter request: its redirect hops and
  retries are wire requests of the same logical request.

### 3.2 Redirects

- The dispatcher follows a `301`, `302`, `303`, `307` or `308` response
  with a `Location` header itself, each hop as a new wire request under the
  permit (§4), always as `GET`.
- **Same-site**: the target (resolved against the request URL) must have
  scheme `https`, the request's exact host, the default port and no
  userinfo. For an adapter declaring `http` (POJ only), a current HTTP request
  may redirect to `http` or `https`, with that same exact host, the default
  port of the target scheme and no userinfo. An HTTPS upgrade is followed on
  the HTTPS client; any later hop back to HTTP is offsite. HTTPS adapters
  continue to refuse every HTTP redirect target (SI-2.04). Otherwise the response is `network{redirect_offsite}` (another
  scheme, host or port) or `network{redirect_userinfo}`, and is not
  followed.
- The adapter's **login paths** (§8, including Timus §8.12) are checked before following:
  a target on a login path is `auth_required`, not followed.
- **Identity-preserving targets only.** Before a hop is followed, the
  adapter resolves the target with `resolve` (§8.1). A task request may be
  redirected only to a URL resolving to the **same identity** (aliases such
  as another URL form or, for AtCoder, the same task under another
  contest); a contest or list request only to the same contest or list.
  A target resolving to another identity, to another kind of reference or
  to nothing is not followed: the adapter's not-available rule (§8.4) or
  `unrecognized{redirect}`. So a page of another task never reaches the
  parser under the requested identity (storage §5.8.1). Timus (§8.12), POJ (§8.32), Acepta el Reto (§8.37) and USACO (§8.18)
  have query identities: keep and validate their queries when resolving
  redirect targets; a path alone does not identify a problem.
- Adapters may classify specific redirect targets before the generic identity
  rule: Codeforces redirects to `/` are `not_found`; gym statement redirects
  to their attachments path are `unsupported{statement_attachment}` (§8.7).
  QOJ, Universal Cup and UOJ archives follow only the one-hop cached-download rule (§8.14, §8.17, §8.21),
  replacing the page identity rule; all rejected attachment redirects,
  including offsite or malformed targets, are `unrecognized{redirect}`.
  HackerEarth practice redirects may change category segments but must retain k
  and slug; exactly `/practice/` is `not_found` and a path/query containing
  `login` is `auth_required` (§8.44), before any target request.
  These targets are never requested. Classification belongs to the adapter's
  resolve/policy layer, not to the dispatcher.
- At most **5** hops are followed. A redirect received after 5 followed
  hops is `network{too_many_redirects}`: a chain costs at most 6 wire
  requests.
- A missing, empty, repeated or unparseable `Location` is
  `network{protocol}`. A redirect status without `Location`, or `300`,
  `304` without a conditional request, `305`, is `network{protocol}`.
- Redirect responses are never cached; their bodies are discarded unread.

### 3.3 Bodies and caps

- **Wire bytes** are the bytes of the message body as received (after
  chunked transfer decoding, before content decoding). The dispatcher reads
  them from the body stream and counts them before any decoder sees them.
- QOJ, Universal Cup and UOJ archives (§8.14, §8.17, §8.21) use adapter-specific wire and decoded caps of
  **32 MiB** (33 554 432 bytes), including cache reads and revalidation.
  Every other request retains the caps below. For this request the body
  memory bound is 32 MiB + 256 KiB; ZIP sample memory is bounded separately.
- **Wire cap 8 MiB** (8 388 608 bytes): a `Content-Length` above the cap is
  refused before the body is read; a stream that delivers byte 8 388 609 is
  stopped there. Both → `network{too_large_wire}`; the connection is
  dropped.
- **Content decoding** by cpf: no `Content-Encoding` or `identity` →
  unchanged; `gzip` or `x-gzip` → cpf's gzip reader. Any other coding
  (`br` included), or more than one coding, → `network{bad_encoding}`.
- **Gzip reader** (RFC 1952, multi-member): cpf parses each member header
  itself and never stores its optional fields: `FEXTRA` is skipped by its
  length (≤ 65 535 bytes, consumed as it streams), `FNAME` and `FCOMMENT`
  are skipped up to their NUL and each may be at most **1024** bytes,
  `FHCRC` is checked; reserved flag bits, a method other than 8, or a field
  over its bound → `network{bad_encoding}`. The deflate payload goes
  through `flate2`'s raw `Decompress` (miniz_oxide backend, no gzip wrapper
  of `flate2`); cpf checks each member's CRC-32 and `ISIZE`. A decoder
  error, a truncated member at the end of a complete wire body, or
  trailing bytes that do not start a member → `network{bad_encoding}`.
- **Decoded cap 8 MiB**: decoding stops when it would produce byte
  8 388 609 → `network{too_large_decoded}`.
- **Memory**, per response: the read buffer (≤ 64 KiB of wire bytes), the
  inflate state (one allocation, reused across members; its size is a
  property of the pinned backend, ≈ 43 KiB, recorded with the pin), a
  bounded skip buffer for header fields (≤ 1 KiB; skipped bytes are not
  kept) and the decoded body (≤ 8 MiB). **Bound: ≤ 8 MiB + 256 KiB** of
  heap above the baseline, established by the counting-allocator tests of
  §10.2 (maximal header fields, many members, output bomb), not by
  argument alone. A pinned backend that exceeds it fails those tests and
  is not integrated.
- **Bounded steps**: each decoding step consumes ≤ 64 KiB of input and
  produces ≤ 256 KiB of output; the attempt deadline (§3.4) is checked
  between steps whatever the step produced, so a stream that produces
  little or nothing (header fields, empty members) cannot outlast it by
  more than one step.
- Bodies of non-`200` responses that need classification (§5, §8.3) are
  read and decoded up to 64 KiB of decoded bytes, then the connection is
  dropped; their wire bytes still count against the request's wire cap
  (32 MiB for QOJ/Universal Cup/UOJ archives, otherwise 8 MiB).

### 3.4 Timeouts and budget

- **Attempt start** `t_start`: the instant of the reservation write (§4.2
  step 6). It is recorded in the permit state as `pending.since` and is the
  one origin of the attempt timeout and of crash recovery (§4.2 step 4).
- **Attempt timeout 30 s**, from `t_start` to the last body byte: the wait
  between reservation and sending, the connection attempts and the
  transfer all count. A request not yet written at `t_start + 30 s` is
  never written. **Connect timeout 10 s** (all connection attempts of one
  wire request together, TCP and TLS, through the proxy if any), inside
  the attempt. Either expiry is a `timeout` outcome (§5).
- **Per-invocation network budget**: **200 wire requests** (every hop,
  retry, conditional request and enumeration counted) and **15 min of
  network time**. The time budget is one absolute monotonic **deadline**
  `D` = the instant of the invocation's first permit acquisition attempt +
  15 min. Cache reads in `--offline` mode cost nothing.
- Every wait and transfer is bounded by `D`: lock acquisition gives up at
  `min(start + 120 s, D)`; a spacing or retry wait that would end after
  `D` is not started; an attempt ends at `min(t_start + 30 s, D)`.
- **Rechecks** immediately before the reservation (§4.2 step 6) and again
  immediately before sending: 200 wire requests already sent, now ≥ `D`,
  or now ≥ `t_start + 30 s`, → `network{budget}` (or `network{timeout}`
  for the last), no request. A request is never sent after `D` or after
  its attempt deadline.
- An exhausted budget fails the logical request in progress and every later
  one of the invocation, each classified `network{budget}`.

### 3.5 Response to the adapter

A successful logical request yields: `final_url` (after hops), `status`
(`200`, LibreOJ POST `201`, or `304` revalidated from the cache), the decoded body (≤ 8 MiB; QOJ/Universal Cup/UOJ archive ≤ 32 MiB),
`Content-Type`, `from_cache` (bool), `fetched_at` (UTC wall clock at the
last body byte, or at the `304`), `body_sha256` (of the decoded body), and
the counts of wire requests, hops and retries it used.

## 4. Permit and cooldown

### 4.1 Location and files

- **Permit directory** `<cache>/http/`, `<cache>` chosen by the first
  rule that applies: `CPF_CACHE_DIR` (non-empty, absolute); configuration
  key `http.cache_dir` (user layer only, §11.1); Linux `$XDG_CACHE_HOME/cpforge`
  when non-empty and absolute, else `$HOME/.cache/cpforge`; macOS
  `$HOME/Library/Caches/cpforge`; Windows `%LOCALAPPDATA%\cpforge`. A value
  that is relative, empty, or missing where needed → `network{permit}`,
  no request; this applies to the environment variables, since a relative
  `http.cache_dir` is already a configuration error (C §3 phase 1, exit 7;
  §11.1 type).
- Per host `h` (the adapter host, lowercase ASCII): `<h>.lock` (lock only,
  never read, written, unlinked or replaced) and `<h>.next` (state). The
  directory is created on first use.
- **State** `<h>.next`: TOML, `schema = 1`, all times Unix epoch
  milliseconds on the wall clock:
  - `next_allowed_at_ms`: no wire request to `h` before it;
  - `written_at_ms`: the wall clock when this state was written;
  - `pending` (optional) with `since_ms` = the attempt start `t_start`
    (§3.4): an attempt whose outcome is not yet known. `pending =
    "request"` from the reservation until the header write; `pending =
    "body"` from then until the outcome write (§4.2). `since_ms` never
    changes within an attempt.

  Valid only when `written_at_ms ≤ next_allowed_at_ms ≤ written_at_ms +
  1 h + 92 s` (the largest persisted cooldown, the fallback `F` of §4.2
  step 4 and the spacing), and a `pending.since_ms ≤ written_at_ms`. Written by atomic replace (storage §4.2).
- **Write result.** A write counts as done when its rename succeeded: from
  then on every process reads the new state (the process-crash level of
  storage §1). A failed directory sync after the rename is a warning
  (durability uncertain), not a write failure. A failed temporary write or
  rename leaves the previous state, which is never less conservative
  (every write only adds or extends).
- **Lock** primitive as the workspace lock (storage §4.5): a process-local
  mutex, then an exclusive OS lock (`flock`; Windows `LockFileEx` on
  `[0, 1)`), non-inheritable, with the identity recheck of storage §4.5.
  Acquisition polls every 50 ms, is cancellable, and gives up at the bound
  of §3.4 (`network{permit_busy}` after 120 s, `network{budget}` at `D`). A
  holder holds it for at most one attempt plus its state writes.
- **Spacing** (*fixed*): `atcoder.jp`, `codeforces.com`, `open.kattis.com`, `yukicoder.me`, `dmoj.ca`, `laptrinhonline.club`, `mcpt.ca`, `coder.husc.edu.vn`, `acm.timus.ru`, `poj.org`, `www.hackerrank.com`, `acm.ecnu.edu.cn`, `infoarena.ro`, `www.dotcpp.com`, `koistudy.net`, `aceptaelreto.com`, `jutge.org`, `acmp.ru`, `qoj.ac`, `contest.ucup.ac`, `uoj.ac`, `usaco.org`, `www.luogu.com.cn`, `quera.org`, `szkopul.edu.pl`, `acmicpc.net`, `www.spoj.com`, `eolymp.com`, `eolympusercontent.com`, `oj.uz`, `static.oj.uz`, `api.loj.ac`, `tioj.ck.tp.edu.tw`, `oj.ntucpc.org`, `acm.cs.nthu.edu.tw`, `train.nzoi.org.nz`, `toph.co`, `matcomgrader.com`, `www.codechef.com`, `zerojudge.tw`,
  `v3.api.judge.yosupo.jp`, `storage.googleapis.com`,
  `judgeapi.u-aizu.ac.jp` and `judgedat.u-aizu.ac.jp` 2 s, `cses.fi` 1 s, `projecteuler.net` 5 s, `informatics.msk.ru` 10 s (robots.txt `Crawl-delay: 10`), measured from the
  **end** of the previous wire request to `h` (§4.2 step 8). Concurrency 1
  per host across every cpf process of the user that resolves the same
  permit directory.

### 4.2 Protocol of one wire request

Instants (wall clock, ms): `t_start` the reservation (§3.4), `t_send` just
before the request is written (`t_start ≤ t_send < t_start + 30 s`),
`t_headers` when status line and headers are complete, `t_end` when the
attempt ends (last body byte read, or the error; `t_end ≤ t_start + 30 s`).
Every expiry is computed once from its instant and written as an absolute
time. **Write time** `t_w`: each state write reads the wall clock once,
immediately before rendering the temporary file, and uses that value as
both `written_at` and the base of its spacing term `t_w + spacing`, which
every write includes in its `max`; so `written_at ≤ next` always holds.
The writes of one attempt are the reservation (`t_w = t_start`), the
header write (`t_wh ≥ t_headers`) and the outcome write (`t_wo ≥ t_end`).
`pending.since` (when present) is `t_start ≤ written_at`. With the bounds
below every write satisfies the validity rule of §4.1.

1. Budget check (§3.4).
2. Acquire `<h>.lock`. An I/O error, an unsupported lock, or a known
   network filesystem (§4.4) → fail closed: `network{permit}`, no request.
3. Read `<h>.next`: absent → `next = 0`; malformed or outside its validity
   rule (§4.1) → `next = now + F` and the state is marked **changed**;
   `too_new` → `network{permit_state}`, never replaced; unreadable (I/O) →
   `network{permit}`. Either failure: release, no request.
4. **Recover and adjust** (on the values read; a change marks the state
   **changed**):
   - *Unfinished attempt* (a `pending` record: its holder died, since no
     one else holds the lock): `pending = request` → `next = max(next,
     since + F)`, **`F` = 30 s (attempt timeout) + 60 s** = 90 s, so the
     fallback ends at least 60 s after the attempt's latest possible end.
     No server cooldown was received: if the site wants a longer pause it
     answers the next request with `429`/`Retry-After`, which is
     honoured, so the cost is at most one extra request. `pending = body`
     → the header cooldown `E_h` is already in `next`; `next = max(next,
     since + F)` covers the unknown body classification (a challenge
     persists 60 s after `t_end ≤ since + 30 s`). The record is dropped.
   - *Clock rollback*: `now < written_at − 1 s` means the wall clock moved
     back. The remaining duration as of the write is kept:
     `next = now + (next − written_at)`.
5. `next − now > 60 s` → write the state if it is **changed** (step 3 or
   4), release, `rate_limited{retry_at = next}`, no request. Otherwise
   wait until `next` while holding the lock (monotonic sleep, bounded by
   §3.4; cancellable: cancellation sends nothing, writes the state if
   changed, and ends the command with the cancellation status, report
   §5.3). A changed state not written here is written by step 6.
6. **Reserve** at `t_start = now`: budget recheck (§3.4); write `next =
   max(next, t_start + spacing)`, `pending = {request, since = t_start}`.
   A failed write → release, `network{permit}`, no request.
7. Budget and attempt-deadline recheck; send the one wire request (§2.2)
   and read the response **while holding the permit**. At `t_headers`,
   before any other await or I/O, the **header write** at `t_wh`: `next =
   max(next, E_h, t_wh + spacing)` with `E_h = t_headers + d_h` (§5,
   preprocessing; the term is absent when there is no `d_h`), `pending =
   {body, since = t_start}`; only then is the body read. For a `200`, the
   body is classified by the adapter's marker table (§8.2) **before**
   step 8, still under the permit; a challenge or login result sets the
   body expiry `E_b = t_end + 60 s`.
8. **Outcome write** at `t_wo`: `next = max(next, E_h, E_b, t_wo +
   spacing, t_end + backoff)` (each expiry term present only when §5 gives
   it; `t_wo + spacing ≥ t_end + spacing`), no `pending`.
9. Release the lock.

- **Bounds of a write**: `next ≤ written_at + 1 h + F + spacing` (the
  largest `E_h`, the fallback and the spacing term), the validity bound of
  §4.1.
- **Spacing survives a delayed send**: step 8 always adds `t_wo +
  spacing` (`t_wo ≥ t_end`), so the next request to `h` starts no earlier than spacing
  after the previous one ended; and a send delayed past `t_start + 30 s`
  never happens (§3.4), so `since + F` always covers a dead attempt.
- **Monotonic extension.** Every write is `max(old, new)` on the values
  read under the lock; a shorter later cooldown never shortens a longer
  one. Only the rollback rule of step 4 lowers the absolute `next`, and it
  keeps the remaining duration.
- **Write failure after sending** (header write or outcome write:
  temporary write or rename failed, after 3 tries within 1 s): the
  permit store cannot be written, so there is nowhere durable for a known
  cooldown. The previous state stays on disk **with its `pending` record,
  which cpf never clears afterwards**: the invocation makes no further
  write and no further wire request to `h` (`network{permit}`), so any
  later process sees an unfinished attempt and applies `since + F`, exactly
  as after a kill. The outcome is classified as §5 says; a **known
  cooldown that could not be persisted** (`E_h` or `E_b`) is reported to
  the user as `cooldown_not_persisted{host, retry_at}` with the known
  expiry. **Residual, accepted** (as for the kill below, under the
  rationale of step 4): a later process may send one request after `since
  + F` although the site asked for longer; the site answers it with
  `429`/`Retry-After`, which is then persisted.
- **No marker, no request**: the `pending` record is part of the
  reservation write (step 6); if that write fails, nothing is sent.
- **Cancellation during an attempt** stops the transfer. After the header
  write, step 8 runs with the known terms (`E_h`, `t_wo + spacing`).
  Before it, step 8 runs with `since + F` and, when headers had already
  arrived, `E_h` (no `pending` left). Then the command ends with the
  cancellation status.
- **Crash windows**: killed after step 6 and before `t_headers` → the next
  process waits until `since + F`; killed after the header write → `E_h`
  persists, plus `since + F` for the unknown body. **Residual, accepted**:
  a kill in the instant between `t_headers` and the completed header write
  (header parsing and one state write, no other await or I/O) loses `E_h`;
  the next process applies `since + F` and the site re-announces its
  cooldown on the next request (at most one extra request, step 4's
  rationale). A kill releases the OS lock with the process.
- **Clocks.** `next` is wall-clock time so that processes share it; waits
  use the monotonic clock. A wall clock that jumps forward shortens a wait
  (accepted); one that jumps back is handled by step 4.

### 4.3 Refusal by a persisted cooldown

A later invocation that finds `next − now > 60 s` after step 4 refuses
before sending (step 5), classified `rate_limited` with `retry_at`. Waits
of at most 60 s are spent in-process and count against the budget.

### 4.4 Filesystem

- The permit directory must be on a supported local filesystem (storage
  §1 list). A lock that succeeds does not prove that locks work on a
  network filesystem, so network and cloud-synced homes are outside the
  guarantee; the documented remedy is `CPF_CACHE_DIR` or `http.cache_dir`
  on a local disk.
- **Refused** (step 2, `network{permit_fs}`): Linux `statfs` `f_type`
  NFS (`0x6969`), SMB (`0x517B`), CIFS (`0xFF534D42`), SMB2
  (`0xFE534D42`), AFS (`0x5346414F`), Ceph (`0x00C36400`), 9P
  (`0x01021997`); macOS `f_fstypename` `nfs`, `smbfs`, `afpfs`, `webdav`;
  Windows `GetDriveTypeW` `DRIVE_REMOTE` or a UNC path. Any other type is
  used as it is (unverified, no warning).

## 5. Outcome table

**Preprocessing** (not a classification; always applied at `t_headers`,
written at §4.2 step 7 whatever happens to the body): the header cooldown
`d_h` is `min(v, 1 h)` for `429` or `503` with usable `Retry-After` `v`;
60 s for `429` without; `max(d_h, 60 s)` when the response has
`cf-mitigated: challenge` or status `403` (also `401` on `projecteuler.net`, §8.13); otherwise none.

Then each wire result is classified by the **first** step that applies. At
most **2 retries per logical request** in total, across all its hops, so a
logical request costs at most 8 wire requests. `a` is the number of the
failed attempt within the logical request (1, 2 or 3) and `s` the host
spacing; the **backoff** after attempt `a` is `s × 2^a` (CSES 2, 4, 8 s;
AtCoder, Codeforces, Kattis, yukicoder, DMOJ, laptrinhonline.club, MCPT, HUSC, Timus, POJ, HackerRank practice, HackerEarth practice, Algotester, KOI Study, Dotcpp, infoarena, EOJ, Acepta el Reto, acmp, NZOI Training, MatCom Online Grader, USACO, Luogu, Quera, Szkopuł, Baekjoon, SPOJ, QOJ, Universal Cup, UOJ, both Eolymp wire hosts, both oj.uz wire hosts, both AOJ wire hosts and both Library Checker wire hosts 4, 8, 16 s; Project Euler 10, 20, 40 s; Informatics 20, 40, 80 s), counted from that attempt's `t_end`: the retry delay
after attempts 1 and 2, and the persisted expiry term after attempt 3.

1. **Transport before headers**: TLS or certificate failure, DNS failure →
   `network{tls}` / `network{dns}`, no retry. Connect error, connection
   reset or closed, connect or attempt timeout → retryable
   (`network{transport}` / `network{timeout}`), backoff.
2. **Challenge**: `cf-mitigated: challenge`, or `403` (also Project Euler `401`) → `challenge` (or
   `auth_required` when the bounded body shows login markers, or for KOI Study
   HTTP 403, §8.46), no retry.
3. **Rate**: `429` or `503` with usable `v` ≤ 60 s → retry, the retry
   waits for `next` (which holds `E_h`); `429` or `503` with usable `v` >
   60 s, or `429` without → `rate_limited`, no retry. The body is not
   needed; a body error does not change the class.
4. **Retryable status**: `502`, `504`, and `503` without usable
   `Retry-After` → retry after the backoff; exhausted → `network{status}`.
5. **Final statuses**: `401` (except Project Euler, step 2) → `auth_required`; `404`, `410` →
   `not_found`; `407` → `network{proxy}`; redirects → §3.2; `304` to a
   conditional request → success from the cache (§6); any other status
   except `200` (`500`, `501`, other `1xx`–`5xx`) → `network{status}`. No
   retry.
6. **Body of a `200`**: an error while reading (reset, timeout) →
   retryable as step 1; a cap, encoding or protocol error (§3.3) →
   `network{…}` as named there, no retry. Otherwise the adapter's body
   classification (§8.2, precedence there) runs before the outcome write:
   challenge markers → `challenge` and `E_b`; login markers →
   `auth_required` and `E_b`; anything else → handed to the adapter.

- **Usable `Retry-After`**: exactly one header field whose value, after
  optional whitespace is removed, is delta-seconds (1–10 ASCII digits, value
  ≤ 2 147 483 647) or an HTTP-date in one of the three RFC 9110 §5.6.7
  formats, year ≤ 9999, strictly later than `t_headers`. A malformed, past,
  equal, overflowing or repeated value is unusable. `v` for a date is the
  date minus `t_headers`, rounded up to whole seconds.
- "Retries exhausted" classifies by the **last** wire result.
- A retry is a new wire request of the same URL through §4.2 (its own
  permit, budget checks and spacing).
- A response that cannot be read to its end because of a cap is never
  retried.

| Wire result | Retry | Expiry terms of the outcome write (besides `t_wo + s`) | Class when final |
|---|---|---|---|
| `200` (or LibreOJ POST `201`), body a task page or other document | — | — | success / adapter result |
| `200` (or LibreOJ POST `201`), body with challenge or login markers | no | `E_b = t_end + 60 s` | `challenge` / `auth_required` |
| connect error, reset, closed, timeout | yes | `t_end + backoff` | `network{transport}` / `network{timeout}` |
| `502`, `504`, `503` without usable `Retry-After` | yes | `t_end + backoff` | `network{status}` |
| `429`/`503` usable `v` ≤ 60 s | yes | `E_h = t_headers + v` | `rate_limited` |
| `429` without usable `Retry-After` | no | `E_h = t_headers + 60 s` | `rate_limited` |
| `429`/`503` usable `v` > 60 s | no | `E_h = t_headers + min(v, 1 h)` | `rate_limited` |
| `403`, Project Euler `401`, or `cf-mitigated: challenge` (any status) | no | `E_h = t_headers + max(60 s, d_h)` | `challenge` / `auth_required` |
| `401` except Project Euler; `404`, `410`; `407` | no | — | `auth_required`; `not_found`; `network{proxy}` |
| TLS, DNS failure | no | — | `network{tls}` / `network{dns}` |
| cap, encoding, redirect, protocol errors (§3.2, §3.3) | no | `E_h` if any | as named there |
| any other status | no | — | `network{status}` |

## 6. Cache and offline

- **Location**: `.cpforge/cache/http/` of the workspace (tool, disposable,
  storage §3; `cpf clean` removes it). One file per entry, named by the
  key: `<64 hex>.entry`.
- **Key**: SHA-256 of `GET <absolute URL>` of the **logical request** (the
  URL the adapter asked for, normalized by its §8 adapter rules). Timus
  (§8.12) retains `?space=1&num=<n>` in this key and in entry `url`/`final_url`;
  USACO (§8.18) retains `?page=viewproblem2&cpid=<n>` likewise. POJ (§8.32)
  keeps `http://` and `?id=<n>`; the full scheme is part of every cache key.
  Acepta el Reto (§8.37) retains `?id=<n>` with HTTPS.
  Different problem numbers have different entries. LibreOJ uses SHA-256 of
  `POST <absolute URL> <body SHA-256 lowercase hex>`; the digest is of the
  exact request bytes, so different problem numbers never share an entry.
  Szkopuł uses SHA-256 of `GET <absolute URL> accept-language:<language>`
  with language exactly `pl` or `en`, even when the response omits `Vary`.
  These entries never share a key with a plain GET or the other language.
- **Entry**: a header block (TOML, `schema = 1`: `url`, `final_url`,
  `stored_at`, `etag`, `last_modified`, `content_type`, the `Vary` field
  names with the request values cpf sent for them, `body_sha256`,
  `body_len`; LibreOJ also has `request_body_sha256`) followed by the decoded
  body of the final `200` or LibreOJ `201`. The optional request digest is
  absent for GET and must match the current POST body before reuse.
  Szkopuł also records `request_language`, which must match the fixed request
  header before reuse (including a copied entry); `Vary: Accept-Language`
  records that same value. Other adapters omit this field. Written by
  temporary file and rename without sync; two writers race harmlessly (last
  rename wins, each complete). Redirect responses themselves are never
  stored.
- **Online use**: an entry is never used without revalidation. The chain
  starts at the logical URL; the conditional headers (`If-None-Match` from
  `etag`, `If-Modified-Since` from `last_modified`) are sent on the wire
  request whose URL equals the entry's `final_url`. An entry whose `Vary`
  values differ from the current request headers is not used and gets no
  conditional request.
- **Transitions** of the entry for key `K` after an online logical request:

  | Final response | Entry |
  |---|---|
  | `200` or LibreOJ `201`, storable | replaced (new `final_url`, validators, body) |
  | `200` or LibreOJ `201` with `Cache-Control: no-store` or `Vary: *` | **removed** (the body is used for this request only) |
  | `304` | kept, its metadata **merged** (RFC 9111 §4.3.4): each of `etag`, `last_modified`, `content_type` and `Vary` present in the `304` replaces the stored one; the stored `Vary` request values are re-recorded from the validating request for the (possibly new) `Vary` names. The body is then parsed with the merged `content_type` (its charset included). With `no-store` or `Vary: *` on the `304`: body used, entry **removed** |
  | `404`, `410`, or a classified page (§8.3 `auth_required`, `challenge`, `not_found`, `not_available`, `unrecognized`) | **removed** |
  | any other failure (network, rate limit, budget) | unchanged |

  Removal unlinks the entry file. A failed unlink is a warning naming the
  entry; that entry may then still be read by a later `--offline` fetch
  (stated residual, the only one).
- **Corrupt entry** (unparseable header, too new, body length or SHA-256
  mismatch, unreadable): ignored, the request is unconditional, and its
  result replaces or removes the entry per the table. Cache errors never
  fail a fetch.
- **`--offline`** (or `http.offline = true`): no permit, no wire request.
  Every logical request reads its entry; the adapter checks that
  `final_url` resolves to the requested identity (§3.2) and parses the
  body as online. A missing, corrupt or mismatching entry → `offline_miss`.
  An offline result may create a problem (the parsed bytes are the same as
  online); its provenance has `from_cache = true` and the stored
  `final_url`.
- The cache holds page bodies locally only (design §7). Durable test bytes
  never depend on it (storage §5.8).

Identity → key → location: adapters validate identities and preserve their
keys independently of storage layout. Fetch uses the workspace mapping for
publication, refetch and contest membership; `.cpforge/fetch/<key>/` and
all recorded identity references remain unchanged. A site/native slash path
is never a CLI problem reference (storage §5.7).

## 7. Canonical sample bytes

Library Checker (§8.10) uses exact response bytes with SHA-256 integrity
checks. Eolymp (§8.24) likewise preserves exact raw response bytes.
QOJ (§8.14), Universal Cup (§8.21) and UOJ (§8.17) use exact inflated ZIP entry bytes with CRC-32 and size
checks. AOJ (§8.15) uses exact UTF-8 JSON sample string bytes. These
adapters do not apply the HTML transformations below. LibreOJ (§8.16)
and Luogu (§8.19) use UTF-8 JSON string bytes and apply only the final-LF
rule below; they preserve CR, NBSP, leading whitespace and existing extra LFs.

The bytes the adapter hands to storage §5.8.1 for each sample input and
answer, published unchanged by fetch and read unchanged by comparators
(compare spec §1.2). Applied in this order:

1. **Charset.** A leading UTF-8 BOM overrides every declaration and is
   removed; the remaining bytes must be valid UTF-8, else
   `parser_failure{utf8}`. Otherwise select the `Content-Type` `charset`
   parameter; if absent, the first `<meta charset>` or
   `<meta http-equiv="Content-Type" content="…charset=…">` declaration
   within the first **1024 raw bytes**; if absent, UTF-8. The byte prescan
   maps every byte to one character (Latin-1), preserving ASCII markup even
   when the body is not UTF-8, then uses the HTML5 tokenizer. Declaration
   creation order and declarations in template fragments count; incomplete
   tags at the boundary do not.
   Trim HTML space and match today's six UTF-8 labels ASCII case-insensitively:
   `utf-8`, `utf8`, `unicode-1-1-utf-8`, `unicode11utf8`, `unicode20utf8`,
   `x-unicode20utf8`. Otherwise resolve with `encoding_rs::Encoding::for_label`;
   accept only a result in that adapter's explicit extra-encoding list.
   Unknown or unapproved encodings give `unsupported{charset}`. Only **acmp
   (§8.30)** opts in, to `WINDOWS_1251` (including `cp1251` and `x-cp1251`
   aliases). All other adapters keep their existing UTF-8-only behavior,
   including validating the whole body before inspecting declarations.
   UTF-8 requires strict validation (`parser_failure{utf8}`); an approved
   legacy encoding uses `decode_without_bom_handling_and_without_replacement`,
   with `None` giving `parser_failure{encoding}`. Nothing is decoded lossily.
   HTML parsing follows after decoding. Cache bodies and `body_sha256` retain
   raw bytes and the response Content-Type; offline refetch repeats decoding.
2. **HTML5 parsing** (WHATWG tokenizer and tree construction, through
   `html5ever`): input-stream CRLF and lone CR become LF; character
   references (named, decimal, hex) are decoded; a NUL character reference
   becomes U+FFFD; the single LF immediately after a `<pre>` start tag is
   dropped (only one).
3. **Text of a sample element**: its descendant text nodes in document
   order; each `<br>` contributes one LF; comments contribute nothing; other
   elements contribute their text. For Codeforces, every direct `div` child
   of the sample `<pre>` also contributes LF after its text, including an
   empty div (`div.test-example-line` is the modern line wrapper). Ignore
   `data-content`; retain ordinary text nodes and `<br>` LFs in document
   order. Thus `<pre>8<br /></pre>` is `8\n`, and adjacent divs containing
   `8` and `9` are `8\n9\n` before the final-LF rule.
4. **Line endings and spaces**: each CR LF pair becomes LF, then each
   remaining CR becomes LF (CRs from character references); each U+00A0
   becomes U+0020. All other characters, including tabs, trailing spaces
   and non-ASCII, are kept and encoded as UTF-8.
   SPOJ (§8.23) then selects labeled sections or paired blocks and removes
   their leading/trailing blank lines; label lines are statement markup,
   not sample data. Inner whitespace stays unchanged. This site-specific
   section selection precedes the final-LF rule.
5. **Final LF**: a non-empty result that does not end with
   LF gets one LF appended. Nothing is removed: leading and trailing blank
   lines, trailing LFs and trailing spaces stay. An empty result stays empty
   (zero bytes).

- Design §6.3 "nothing is trimmed afterwards" holds: steps 1–5 are the
  documented extraction algorithm (including SPOJ section selection before
  step 5), and no later stage changes the bytes.
  The plan's "exactly one LF" is narrowed to step 5, because removing a
  trailing LF can change an input whose last line is empty; the appended LF
  is invisible to `tokens` and `lines` (compare spec §3, §4) and makes the
  final line a complete line for `exact`.
- Each canonical sample is ≤ the decoded cap; at most 64 pairs per page
  (storage §5.8.1; more → `parser_failure{too_many_samples}`, except
  Codeforces, Kattis, yukicoder, DMOJ, HUSC, Timus, acmp, USACO, Luogu, Baekjoon, QOJ, Universal Cup, UOJ, Eolymp, HackerRank practice and HackerEarth practice use `parser_failure{pairing}`).

## 8. Adapters

### 8.1 Interface

- `resolve(url) → ProblemRef | ContestRef | SectionRef | unsupported`:
  pure, no request; it normalizes the URL and derives the identity
  (storage §2.1) from the URL only, never from page text. Most adapters drop
  the query; Timus (§8.12), POJ (§8.32), USACO (§8.18), Szkopuł (§8.20), Acepta el Reto (§8.37) and acmp (§8.30) validate their queries before normalization and keep
  the canonical identity query in requests, cache keys and provenance. Recognised
  query-based sites (§8.26) likewise resolve the raw query, without requests.
  Informatics (§8.43) retains its canonical `chapterid` query in the problem
  URL and uses the id in its API request path/cache key/provenance.
- `fetch_problem(ProblemRef) → Problem(parsed problem) | failure` (including
  TIOJ, NTUCPC, NTHU OJ, NZOI Training, Toph, MatCom Online Grader, CodeChef, ZeroJudge, acmp, POJ, HackerRank practice, HackerEarth practice, Algotester, KOI Study, Jutge, Dotcpp, infoarena, EOJ, Acepta el Reto, Informatics and MCPT, §8.27–8.30, §8.32–8.33 and §8.35–8.51);
  `fetch_contest(ContestRef) → Contest{identity, url, title?, members} |
  failure` (AtCoder, CSES, Codeforces, yukicoder, Universal Cup, NTUCPC, Toph and MatCom); `fetch_section(SectionRef) → ProblemSet{site,
  section, members} | failure` (CSES). The shapes are those of storage
  §5.8.1. Recognised sites without a parser (§8.26), including Codeforces EDU,
  fail `fetch_problem` before any request, permit, cache lookup or budget use.
- Every parsed `Problem` explicitly sets all fields, including optional `io`:
  input/output each either a validated file name or standard I/O. All current
  adapters report standard/standard except Codeforces, USACO and infoarena, which derive
  it from the page. A placeholder has no page and no description. Site names
  reuse configuration §6.2 validation before publication.
- Every result carries **provenance** (`url`, `final_url`, `fetched_at`,
  `status`, `body_sha256`, `from_cache`; saved pages add `source` and omit
  `status`, §8.31), **warnings** (§8.2) and
  **availability** of `title`, `kind`, `limits.time_ms`,
  `limits.memory_bytes`. A field that cannot be parsed is unavailable and
  gives a warning; it never fails the fetch, except required REST metadata
  members (§8.10, §8.15, §8.28 and §8.29). A field the site does not publish is
  unavailable without a warning. A `title` over 1024 bytes is unavailable.
- `fetch_problem` for recognised sites without a parser (§8.26) issues no
  requests. Otherwise it issues exactly one logical request (the task page), except
  Library Checker (§8.10), which uses 3 + 2N logical requests; QOJ
  (§8.14), which uses a page and, when linked, an attachments request
  (three wire requests including the single download redirect), UOJ
  (§8.17), which uses a page and an optional sample archive request
  (two wire requests directly or three with its single redirect), Universal Cup
  (§8.21), which reuses QOJ with a direct or one-hop archive response, and AOJ
  (§8.15), which uses a description request and, for batch problems, a
  samples request. Eolymp (§8.24) uses an HTML / Flight page and separate
  raw sample asset requests; oj.uz (§8.25) uses a page and an optional
  attachment ZIP request. LibreOJ (§8.16) uses one JSON POST request.
  Szkopuł (§8.20) uses one Polish page request and, only
  after a PDF, one English page request. AOJ provenance describes the description API response;
  each API response has a separate cache entry. QOJ, Universal Cup and UOJ
  provenance describes the problem page; page and archive have separate
  cache entries. An enumeration
  issues exactly one (the list page). TIOJ (§8.27), CodeChef (§8.28),
  ZeroJudge (§8.29), acmp (§8.30) and NZOI Training (§8.35) each use one logical request; CodeChef
  and ZeroJudge use JSON APIs with provenance of the API response and a
  separate canonical page URL. Informatics (§8.43) also uses one JSON GET,
  API provenance/cache key and a separate canonical Moodle page URL; that
  shell is never requested.
  Library Checker provenance describes
  the metadata API response; every asset has its own cache entry.
  Library Checker, AOJ, CodeChef, ZeroJudge and Informatics API identity checks replace page resolution and
  HTML markers.
- **Identity of the page**: the response's `final_url` must resolve to the
  requested identity (task) or the requested contest or list (enumeration),
  online and from the cache; redirects are limited accordingly (§3.2).
  Timus resolution includes `space` and `num` from the query (§8.12); USACO includes `page` and `cpid` (§8.18); POJ includes `id` (§8.32); Acepta el Reto includes `id` (§8.37). A
  different number or an invalid query fails this check even on the same path.
  Otherwise the result is `unrecognized{redirect}` and no parsed problem
  exists.

### 8.2 Recognition and warnings

- **Positive recognition.** Each adapter has a **marker table** in its
  module: required markers (statement container, title element, limit
  line) and, separately, login markers, challenge markers,
  not-available markers and unknown-task markers. Body classification order (first match wins):
  challenge markers → `challenge`; login markers → `auth_required`;
  not-available markers → `not_available`; the adapter's unknown-task
  markers (a site document saying the task does not exist, served with
  `200`) → `not_found`; every required marker → task
  page (enumeration pages likewise with their own required markers);
  otherwise → `unrecognized`. It runs under the permit, before the outcome
  write (§4.2 step 7), so a challenge or login body persists its cooldown.
  A `200` document is a task page only when every
  required marker is present exactly once (the limit line at least once).
  Otherwise it is classified (§8.3) and nothing is returned: no parsed
  problem, so storage writes only the attempt status (storage §5.8.1,
  §5.8.9), and nothing is published.
- **Zero samples** are a result only when the page is recognized **and** no
  element of the document matches a sample heading pattern of either
  statement language. A recognized page with sample headings that do not
  pair (§8.4, §8.5, §8.7, §8.11, §8.12, §8.18) is `parser_failure`, never zero samples. A zero-sample
  result carries the warning `no_samples` (storage §5.8.4 creation). Timus
  (§8.12) uses statement `table.sample` elements instead of sample headings;
  no such table gives `no_samples`, and a malformed one is a pairing failure.
  Algotester (§8.42) similarly uses `table.sample-test-table` rows; absent
  or empty tables give `no_samples`, malformed rows fail pairing.
  Project Euler (§8.13) always returns zero samples with `no_samples`; statement
  examples are prose, never input/answer pairs. Luogu (§8.19) uses the embedded
  JSON samples array; an empty array gives `no_samples`, malformed pairs fail.
  Szkopuł (§8.20) records PDF-only pages with `statement_pdf` and `no_samples`;
  unpairable HTML labels give `samples_unparsed` and `no_samples`, retaining
  the problem with zero samples. SPOJ (§8.23) likewise retains the problem
  with `no_samples` and `samples_unparsed` for missing or unpairable examples.
  POJ (§8.32) retains unpairable sample headings with the same two warnings,
  as does laptrinhonline.club (§8.34) for unpairable labels.
- **Hints**, reported as warnings and never applied: `tolerance_hint`
  (absolute/relative error statement), `multiple_answers_hint`,
  `language_fallback` (§8.4), `limits_unparsed{field}`, `title_unparsed`;
  Szkopuł (§8.20) adds `statement_pdf`, `samples_unparsed` and
  `statement_language{en}`. SPOJ (§8.23), POJ (§8.32) and laptrinhonline.club (§8.34) also use `samples_unparsed`.
- The marker tables are code, not configuration. Each entry has a
  synthetic fixture that removes it (→ `unrecognized`) and the private
  corpus (§9.3) holds the real structural variants.

### 8.3 Failure classes

| Class | Meaning | Retried |
|---|---|---|
| `auth_required` | login page (login markers), redirect to a login path, KOI Study `403`, `401` except Project Euler | no |
| `challenge` | `403` except KOI Study (§8.46), Project Euler `401`, `cf-mitigated: challenge`, or challenge markers; persists a cooldown of at least 60 s (§5) | no |
| `rate_limited` | §5 rows, or a persisted cooldown over 60 s (§4.3); carries `retry_at` | §5 |
| `not_found` | `404`, `410`, the adapter's unknown-task document, or Codeforces redirect to `/` | no |
| `not_available` | recognized not-available markers (contest not started, task not public) | no |
| `unsupported` | URL form or task kind not supported, URL with userinfo, CSES collection, invalid Codeforces/USACO/infoarena file-I/O names or NZOI Training file I/O (`file_io`) or gym attachment-only statement (`statement_attachment`), charset not approved by the adapter; saved-page mode not supported (`from_html`, §8.31); recognised problem without a parser (`no_parser`), recognised contest/list (`contest_no_parser`), or derived key over 64 bytes (`identity_too_long`) | no |
| `unrecognized` | a `200` document that is not a recognized page and matches no other row; a redirect or cached `final_url` to another identity (`{redirect}`) | no |
| `parser_failure` | recognized page with inconsistent content (pairing, duplicates, > 64 pairs, malformed UTF-8 (`utf8`) or unmappable legacy bytes (`encoding`)) | no |
| `network` | transport, TLS, DNS, timeout, caps, encoding, redirect, protocol, status, proxy, permit, budget; carries `reason` | §5 |
| `offline_miss` | `--offline` and no usable cache entry | no |

- Design §7's "challenge/rate limit" is two classes here; its "valid problem
  without samples" is the warning `no_samples`, not a failure.
- **Challenge detection** (resolves the plan's open question): only `403`,
  the `cf-mitigated: challenge` header, or a challenge marker of the
  adapter. Any other unrecognized `200` document is `unrecognized`. Both
  publish nothing; the difference is the message.
- Every class is a fetch failure of the problem (storage status `outcome =
  "failed"`, `reason = "<class>[: <reason>]"`) and the failure class
  `site`, exit 12 (report §5.1, §5.2; a bulk selection in which other
  members committed exits 9). When the problem did not exist, every class
  makes the attempt eligible for a placeholder (storage §5.8.15), created
  only with `--create-on-failure` or an interactive approval; a created
  placeholder makes the problem partial (9). Cancellation is not a class:
  report §5.3.

### 8.4 AtCoder

- **Host** `atcoder.jp`. Login path prefix `/login`.
- **URLs** (`http` accepted and normalized to `https`; trailing `/`, query
  and fragment dropped; lowercase only):
  `/contests/<c>/tasks/<t>` → task; `/contests/<c>` and
  `/contests/<c>/tasks` → contest. Anything else → `unsupported`.
- **Identity** `atcoder:<t>`, key `atcoder-<t>`; contest
  `atcoder:<c>`, key `atcoder-<c>`. Storage §2.1 maps identities to
  workspace locations: flat `problems/atcoder-<t>` / `contests/atcoder-<c>`,
  site `problems/atcoder/<t>` / `contests/atcoder/<c>`. Native grammar for `<t>`
  and `<c>`: `[a-z0-9][a-z0-9_-]{0,55}`.
- **Canonical URL** of a task: `https://atcoder.jp/contests/<c>/tasks/<t>`
  with the contest of the request. A task fetched through another contest
  changes `url` by storage §5.8.4 step 6.
- **Language** (`sites.atcoder.language`, `en` or `ja`, default `en`). A
  page has an English section, a Japanese section, or (older pages) one
  unmarked section, which counts as Japanese. The configured section is
  used when present, else the other one with the warning
  `language_fallback`. Samples are taken from the chosen section only. The
  chosen section without sample headings while the other has some →
  `parser_failure{language_mismatch}`. Two sections of one language →
  `parser_failure{duplicate_section}`.
- **Pairing** within the chosen section: sample input headings and sample
  output headings carry numbers `n`; inputs and outputs must each be
  exactly `1..N` (no gap, no repeat) with the same `N`. Each sample heading
  must sit in its own **sample container** (the nearest enclosing element
  of the container kind in the marker table) holding exactly that one
  sample heading and exactly one `<pre>`, after the heading; that `<pre>`
  is the sample element. A heading without its own container, a container
  with zero or several `<pre>`, a `<pre>` shared by two headings, or a
  `<pre>` inside the chosen section that belongs to no sample container
  and matches the sample-block marker (an orphan) →
  `parser_failure{pairing}`. Input `n` without output `n`, a repeat or a
  gap → `parser_failure{pairing}`. Every sample element is used once. Pair
  `n` has ordinal `n`.
- **Title**: the title element's text, ASCII whitespace runs collapsed and
  trimmed, a leading `<label> - ` prefix removed.
- **Limits**: the limit line's time (`<number> sec`, `<number> ms`) and
  memory (`<number> KB|KiB|MB|MiB|GB|GiB`; K = 2^10, M = 2^20, G = 2^30,
  the site's MB convention). A time not a whole number of milliseconds, or
  an unparseable value → that field unavailable, `limits_unparsed`.
- **Kind**: `batch`; `interactive` when an interactive marker is present
  (then `samples = []`, no interactor fetched, warning
  `interactive_samples_skipped`); a task of a heuristic contest (contest id
  starting `ahc`) or any other kind marker → `unsupported{kind}`.
- **Contest enumeration**: one logical request to `/contests/<c>/tasks`.
  Recognized by the task table marker; each row gives a label (storage
  §5.2 label grammar, else `parser_failure{label}`) and a task link of the
  task URL form (else `parser_failure{member}`). Duplicate labels or tasks
  → `parser_failure`. More than 10 000 rows → `parser_failure{too_many}`.
  Not-started or private contests are `not_available` (markers or a
  redirect to the contest top or login).

### 8.5 CSES

- **Host** `cses.fi`. Login path prefix `/login`.
- **URLs** (normalized as in §8.4: HTTP becomes HTTPS; a trailing `/`,
  query and fragment are dropped): `/problemset/task/<n>` and
  `/problemset/view/<n>` → problemset task; `/problemset` and
  `/problemset/list` → the problem list. `/<c>/list` and `/<c>` →
  contest, where `<c>` matches `[1-9][0-9]{0,6}`; `/<c>/task/<L>` →
  contest task, where `<L>` matches `[A-Z][A-Z0-9]{0,3}` exactly as
  written (case-sensitive). A lowercase URL label is `unsupported`.
  `/<c>/text/...`, `/<c>/scores`, `/<c>/messages`, `/<c>/stats` and any
  other `/<c>/...` path are `unsupported`, with zero requests.
  Collection pages `/boi/...`, `/ceoi/...`, `/dt/...`, `/contests` and
  `/courses` are `unsupported`, with zero requests and a message to open
  one of its numbered contests instead, e.g. `https://cses.fi/<c>/list/`.
  All other paths are `unsupported` too.
- **Identities**: the problem native grammar is
  `[1-9][0-9]{0,6}(-[a-z][a-z0-9]{0,3})?`.
  Problemset task `cses:<n>`, key `cses-<n>`, locations
  `problems/cses-<n>` (flat) or `problems/cses/<n>` (site), canonical URL
  `https://cses.fi/problemset/task/<n>`, keeps its numeric-only id.
  Contest task `cses:<c>-<l>` uses the lowercase label `<l>`, key
  `cses-<c>-<l>`, locations `problems/cses-<c>-<l>` (flat) or
  `problems/cses/<c>-<l>` (site), canonical URL
  `https://cses.fi/<c>/task/<L>` with `<L>` the uppercase form of `<l>`.
  Contest identity `cses:<c>`, native grammar `[1-9][0-9]{0,6}`, key
  `cses-<c>`, locations `contests/cses-<c>` (flat) or
  `contests/cses/<c>` (site), canonical list URL
  `https://cses.fi/<c>/list/`. Task `final_url` must resolve to the same
  task identity; enumeration `final_url` to the same contest (§8.1).
- **Task recognition**: problemset and contest tasks require `div.md`, a
  page `h1` outside the statement and `ul.task-constraints`. Contest pages
  have `div.title-block` containing an `h3` contest link before the title
  `h1`, sidebar `ul.contest-time` with Start/End entries, and trailing task
  navigation. These do not supply samples or identity. Statement headings
  may also be `h1` (`id="input"`, `id="example"`, etc.).
- **Contest enumeration**: one logical request to `/<c>/list/`;
  `div.title-block > h1` is the contest title. Inside `div.content`,
  enumerate `li.task` in `ul.task-list.contest` in document order.
  Ignore `li.text` and `li.link`, including General text links
  `/<c>/text/<n>/`; ignore statement-language forms (`/set_lang.php`,
  `select[name=stmt_lang]`). The label is the `<b>` text and must match
  `[A-Z][A-Z0-9]{0,3}` and equal the link's `<L>`; otherwise
  `parser_failure{label}`. The link must be `/<c>/task/<L>` of this
  contest; otherwise `parser_failure{member}`. Link title leading spaces
  and the `span.task-score` contents (empty icon or `-`) are ignored.
  Duplicate labels or identities → `parser_failure{duplicate}`;
  no `li.task` → a recognized empty contest, as for AtCoder;
  more than 10 000 members → `parser_failure{too_many}`.
  This is the same `Contest` selection and shared machinery as AtCoder:
  membership, mapped `contests/` directory, `--only`, 50-member bound,
  budgets, refetch, offline/cache, status, fsck and selection all apply.
- **Access**: a `200` list or task whose `div.content` has only the text
  `Please login to join the contest` → `auth_required`. The ordinary
  header Login link is not a login marker. A `404` contest → `not_found`.
  No not-started document is known: such a document is `unrecognized`;
  there is no invented not-started marker. No CSES statement-language
  setting exists; statements are taken as served.
- **Samples**: each example block (one or several numbered examples) is a
  sequence of labelled elements: an input label whose **next element
  sibling** is a `<pre>` (the input), then an output label whose next
  element sibling is a `<pre>` (the answer). Pairs are taken in document
  order, ordinal from 1. A label whose next sibling is not a `<pre>`, an
  input without its output, two outputs for one input, or a `<pre>` in the
  block that follows no label (an orphan) → `parser_failure{pairing}`.
  Every sample element is used once.
- **Title**, **limits** (`<number> s`, memory as in §8.4), **kind**
  (`interactive` by marker, as in §8.4) as for AtCoder.
- **Unknown id**: the site's not-found document or `404` → `not_found`.
- **Section enumeration** (`--all-in-section` with a problemset task URL):
  one logical request to `/problemset/`; the section is the one whose task list holds
  the task; members are that list in order, each label its native id, the
  `section` name the section heading's text (whitespace collapsed). The
  task is not in any section → `parser_failure{section}`.

### 8.6 Bulk selections

- A contest or section selection costs exactly one enumeration logical
  request. Storage §5.8.1 then applies `--only <labels>` and the 50-member
  bound **before any member request**: a refusal after the enumeration
  leaves exactly the enumeration's wire requests sent.
- Each member costs one logical request; all count against one
  invocation budget (§3.4). A budget exhausted during the member loop
  classifies the remaining members `network{budget}` (the command is
  partial).
- The enumeration page is not fetched again for its own task (a section
  task named on the command line is fetched once, as a member).

- Members failed in the loop, including those classified `network{budget}`
  without a request, are eligible for placeholders (storage §5.8.15) under
  one approval for the invocation. A failed enumeration creates none.

### 8.7 Codeforces

- **Access and host**: site token `codeforces`, exact host `codeforces.com`
  only. `www.`, mirrors and mobile subdomains (including `m*.codeforces.com`)
  are unsupported. Best-effort public HTML only: no cookies, login, API or
  attachment fetching. Login path prefix `/enter`. Courtesy spacing 2 s,
  concurrency 1, through the shared dispatcher, permit, cache and budgets.
  Challenges are the shared `403` and `cf-mitigated: challenge` rules,
  `<title>` containing `just a moment` case-insensitively, and the CSES
  Cloudflare marker table (`challenge-form`, `challenge-running`,
  `cf-chl-content`, `cf-chl-container`, script `window._cf_chl_opt`).
- **URLs**: normalize HTTP to HTTPS; drop trailing `/`, query and fragment.
  `<c>` matches `[1-9][0-9]{0,5}`, `<g>` matches `[1-9][0-9]{5,6}`,
  and `<L>` matches `[A-Z][A-Z0-9]{0,3}` exactly, including case.
  `/problemset/problem/<c>/<L>` and `/contest/<c>/problem/<L>` select the
  same problem; `/gym/<g>/problem/<L>` selects a gym problem.
  `/contest/<c>` and `/gym/<g>` select contests. Everything else, including
  problemset lists, `/contest/<c>/problems`, standings, blog, profile,
  group and acm pages, is `unsupported` with zero requests. EDU problem
  URLs are recognised without a parser (§8.26); EDU practice contest lists
  give `unsupported{contest_no_parser}` and other EDU paths `unsupported{url}`.
- **Identity**: with `<l>` the lowercase label, problem native grammar is
  `([1-9][0-9]{0,5}|gym[1-9][0-9]{5,6}|edu[1-9][0-9]{5,6})-[a-z][a-z0-9]{0,3}`:
  `codeforces:1950-a`, `codeforces:1791-g1`, `codeforces:gym100001-a`.
  The key is `codeforces-<native>`; locations are `problems/<key>` (flat)
  or `problems/codeforces/<native>` (site). Canonical problem URLs are
  `https://codeforces.com/contest/<c>/problem/<L>` or
  `https://codeforces.com/gym/<g>/problem/<L>`. The problemset URL is an
  alias; a redirect between these forms preserves identity.
  Contest native grammar is `[1-9][0-9]{0,5}|gym[1-9][0-9]{5,6}`:
  `codeforces:<c>` or `codeforces:gym<g>`, the same key rule and mapped
  `contests/` locations. Submit stage URLs are
  `https://codeforces.com/contest/<c>/submit/<L>` and
  `https://codeforces.com/gym/<g>/submit/<L>`.
- **EDU**: `/edu/course/<course>/lesson/<lesson>/<step>/practice/contest/<cid>/problem/<L>`
  gives `codeforces:edu<cid>-<l>` with the EDU canonical URL and
  `unsupported{no_parser}` before any request. There is no submit URL.
  Existing contest forms never accept an `edu` contest part (§8.26).
- **Problem recognition**: one logical request to the canonical URL for public/gym problems.
  Require exactly one `div.problem-statement` and its child `div.header`;
  the header holds exactly one each of `div.title`, `div.time-limit`,
  `div.memory-limit`, `div.input-file`, `div.output-file`. Each property
  starts with a `div.property-title` child followed by a text node containing
  its value. A missing or repeated required marker is `unrecognized`.
  Title text is whitespace-collapsed; strip a leading `<L>. ` only if the
  prefix matches the requested label, otherwise retain it. Empty or
  over-1024-byte titles give `title_unparsed`.
- **Limits and I/O**: time `<number> second` or `<number> seconds`, decimal
  allowed; store whole milliseconds only, otherwise `limits_unparsed{time_ms}`.
  Memory is `<number> megabytes` (M = 2^20) or `<number> kilobytes` (2^10),
  otherwise `limits_unparsed{memory_bytes}`. Input is standard when its value is
  `standard input` or `stdin` (older problems), output when it is
  `standard output` or `stdout`; CSS classes are not consulted. Anything
  else is the collapsed literal file name. Validate both sides with the
  configuration §6.2 `config.io` validator (portable names and distinct
  collision keys); invalid names give `unsupported{file_io}`, without
  publication. Adapter output explicitly describes each side as standard or
  a file. Creation records file sides under `[config] io`; refetch compares
  the effective declaration and warns without editing it (S §5.8.4).
- **Kind**: statement text containing `this is an interactive problem`
  case-insensitively, or `span.tag-box[title="Interactive problem"]`, gives
  `interactive`, empty samples and `interactive_samples_skipped`. Batch
  pairing checks are skipped for interactive statements, as for AtCoder.
- **Samples**: `div.sample-tests` (heading `Example` or `Examples`) holds one
  or more `div.sample-test` blocks. Each block's direct `div.input` and
  `div.output` children contain a `div.title` and exactly one `<pre>`.
  Pair input then output, in document order across all blocks, ordinals
  starting at 1; canonical bytes follow §7. Missing output, two outputs,
  zero or multiple pre elements, inconsistent sample structure, or more
  than 64 pairs is `parser_failure{pairing}`. No sample container and no
  sample heading anywhere gives zero pairs and `no_samples`.
- **Redirect classification** (before following): a problem or contest
  redirect to `/` is `not_found`. A gym problem redirect to its own
  `/gym/<g>/attachments` is `unsupported{statement_attachment}` with the
  message “the statement is only an attachment; add the tests manually
  (cpf test add)”. Attachments (PDF, DOC, archives or any other format)
  are never requested, downloaded or parsed: formats vary and manual entry
  is the user's choice. Redirect to `/enter…` is `auth_required`. These
  refusals cost exactly one request. Any other off-identity redirect is
  `unrecognized{redirect}` under §3.2.
- **Contest**: one logical request to `/contest/<c>` or `/gym/<g>`, recognized
  by exactly one `table.problems`. Enumerate every `tr` with a direct
  `td.id` child; skip header rows. Collapse the id text and validate `<L>`
  (`parser_failure{label}` otherwise). The id must hold exactly one link,
  whose href is exactly `/contest/<c>/problem/<L>` or
  `/gym/<g>/problem/<L>` for this contest and label; otherwise
  `parser_failure{member}`. Duplicates give `parser_failure{duplicate}`;
  zero rows is a recognized empty contest; more than 10 000 rows gives
  `parser_failure{too_many}`. Title is the collapsed text of the sidebar
  `table.rtable th a` whose href is the contest path; absent or invalid
  title gives `title_unparsed`. Use the shared `Contest` selection,
  membership, `--only`, 50-member bound (§8.6), budgets, refetch,
  offline/cache, status, fsck and layout machinery.

### 8.8 Kattis

- **Access and host**: site token `kattis`; accept `open.kattis.com` and
  `<instance>.kattis.com`, where the instance is one DNS label matching
  `[a-z0-9][a-z0-9-]{0,62}`. Canonical requests always go to `open.kattis.com`;
  bare `kattis.com` is unsupported.
  Public HTML only, login path prefix `/login`, courtesy spacing 2 s and
  concurrency 1 through the shared dispatcher, permit, cache and budgets.
  Challenge classification uses the shared Cloudflare table of §8.7 and
  shared `403` / `cf-mitigated: challenge` rules. Apply §8.2 classification
  order; `404` is `not_found`, login redirects are `auth_required`, and
  redirects to another problem are `unrecognized{redirect}` before following.
- **URLs and identity**: `/problems/<id>` or `/contests/<c>/problems/<id>`
  on any accepted Kattis host, where `<id>` matches
  `[a-z0-9]{1,56}` exactly as written (longer ids exceed the key bound; real ids are short); uppercase is unsupported. Normalize
  HTTP to HTTPS, drop trailing slash, query and fragment. Canonical URL
  `https://open.kattis.com/problems/<id>`, identity `kattis:<id>`, key
  `kattis-<id>`, site location `problems/kattis/<id>` (flat `problems/<key>`).
  Problems share one site-wide namespace. A problem not public on open
  fails `not_found` and is placeholder-eligible under storage §5.8.15.
  `/contests/<c>` and `/contests/<c>/problems` give
  `unsupported{contest_no_parser}` before any request.
  All other paths, including `/problems/<id>/file/...`,
  statistics, problem lists, submissions and users, are `unsupported` with
  zero requests. There are no Kattis contests, sections or bulk selection;
  `ContestIdentity` refuses `kattis`. The submit stage prints no URL.
- **Recognition and title**: require exactly one each of
  `h1.book-page-heading`, `div.problembody` and `div.problem-summary`.
  Missing or repeated markers are `unrecognized{markers}`. Title is the
  heading text with whitespace collapsed; empty or over-1024-byte titles
  give `title_unparsed`.
- **Limits**: only `span.problem-summary-item` entries within the summary
  count. The entry whose `title` attribute starts with `CPU time limit:`
  supplies seconds (`s` = 1000 ms), including decimal `0.5 s` / `2.5 s`.
  The entry with `title` starting `Memory limit:` supplies `MB` (2^20 bytes)
  or `GB` (2^30). Require one matching entry per field and a positive whole
  result; missing, repeated or unparsed entries give an unavailable field
  and `limits_unparsed{time_ms}` / `limits_unparsed{memory_bytes}`.
  Ignore metadata cards (`span.info_label` CPU Time limit / Memory limit).
- **Kind and hints**: an `h2` in the statement whose collapsed text equals
  `Interaction` means interactive: empty samples and
  `interactive_samples_skipped`, skipping batch pairing validation.
  Otherwise batch. Apply the shared CSES tolerance and multiple-answer
  phrase tables to the statement text, including “absolute or relative
  error” → `tolerance_hint`.
- **Samples**: read only `table.sample` inside `div.problembody`, in document
  order. Each table has exactly two rows: two `th` with collapsed texts
  `Sample Input <n>` and `Sample Output <n>` with the same number, then two
  `td`, each containing exactly one `pre` (input, answer). Numbers start at
  1 with no gap or repeat. Any other shape, missing or extra pre, numbering
  error or more than 64 tables is `parser_failure{pairing}`. Canonical bytes
  follow §7 unchanged (HTML5 drops the single LF after pre; ensure final LF).
  No tables and no `Sample Input` text anywhere means zero pairs and
  `no_samples`; a `Sample Input` header outside a well-formed table is a pairing
  failure. Samples ZIPs and other attachments are never requested.

### 8.9 yukicoder

- **Access and host**: token `yukicoder`, exact host `yukicoder.me` only.
  Public HTML, login path prefix `/auth`, courtesy spacing 2 s, concurrency
  1 through the shared dispatcher, permit, cache and invocation budgets.
  Use the shared Cloudflare marker table and challenge status/header rules.
  `404` is `not_found`; login redirects are `auth_required`; redirects to
  another problem are `unrecognized{redirect}` before following.
- **URLs and identity**: `/problems/no/<n>` selects a problem, where `<n>`
  matches `[1-9][0-9]{0,6}`. `/contests/<c>` selects a contest, where `<c>`
  matches `[1-9][0-9]{0,5}`. Normalize HTTP to HTTPS and drop trailing slash,
  query and fragment. Canonical URLs are
  `https://yukicoder.me/problems/no/<n>` and `https://yukicoder.me/contests/<c>`.
  Identities are `yukicoder:<n>` / `yukicoder:<c>`, keys `yukicoder-<native>`;
  site locations `problems/yukicoder/<n>` / `contests/yukicoder/<c>`
  (flat `problems/<key>` / `contests/<key>`).
  Submit URL: `https://yukicoder.me/problems/no/<n>/submit`.
  Every other path, including `/problems/<internal id>`, submit paths,
  problem/contest lists, submissions, users, wiki and `/api/...`, is
  `unsupported` with zero requests. No language setting applies.
- **Problem recognition**: inside exactly one `div#content`, require exactly
  one `h3` and one `div.problem-header-main`. The h3 contains `No.<n> `
  followed by a span with the title; its number must match the request.
  Missing, repeated or mismatched markers give `unrecognized{markers}`.
  The unknown-number response is a `200` problem list: `table.problems-table`
  inside the content with no problem h3 means `not_found`.
  Title is the span text with whitespace collapsed; empty or over-1024-byte
  titles give `title_unparsed`.
- **Limits and kind**: use only the header's first direct div child,
  whitespace collapsed. `実行時間制限 : 1ケース <number>秒` supplies decimal
  seconds, requiring whole milliseconds; `メモリ制限 : <number> MB` supplies
  bytes with MB = 2^20. Missing or unparsed values give the respective
  `limits_unparsed{time_ms}` / `limits_unparsed{memory_bytes}`.
  `標準ジャッジ問題` means batch; `スペシャルジャッジ問題` means batch plus
  `multiple_answers_hint`; `リアクティブ問題` means interactive, empty samples
  and `interactive_samples_skipped`. The label is the first word of its
  `/`-separated item; a note after it (real pages: `スペシャルジャッジ問題
  （複数の解が存在する可能性があります）`, `リアクティブ問題 （詳しくはこちら）`)
  is ignored. Any other judge label (including `コミュニケーション`) or no
  label is `unsupported{kind}`.
  Apply AtCoder's tolerance and multiple-answer phrase tables to statement
  text too, including `絶対誤差` / `相対誤差` → `tolerance_hint`.
- **Samples**: every `div.sample` inside the content, in document order,
  contains one `h5` `サンプル<k>` (1, 2, … without gaps or repeats) and one
  `div.paragraph`. Its direct children contain, in order, `h6` `入力`,
  immediately followed by a pre, then `h6` `出力`, immediately followed by a
  pre (next element siblings). Ignore explanation children and `data-file`.
  Any other shape, missing/extra pre, numbering error or more than 64 pairs
  gives `parser_failure{pairing}`. Canonical bytes follow §7 unchanged.
  Input-format pre blocks outside samples are ignored. No sample blocks and
  no sample heading gives zero pairs and `no_samples`; `h4` `サンプル` without
  blocks is a pairing failure. Reactive `h4` `応答サンプル` is never parsed.
- **Contests**: require exactly one `table.contest-problems-table`. Each
  `tbody tr` with `td.col-index` supplies its collapsed label, matching
  `[A-Z][A-Z0-9]{0,3}`, else `parser_failure{label}`. Require one `td.col-no`
  and one `td.col-title` containing exactly one link with exact href
  `/problems/no/<n>` whose number equals the collapsed col-no text; malformed
  membership is `parser_failure{member}`. Preserve document order and use
  problem identity `yukicoder:<n>`. Duplicate labels or members give
  `parser_failure{duplicate}`; zero rows is a recognized empty contest;
  more than 10 000 rows gives `parser_failure{too_many}`.
  Title is the document title, whitespace collapsed, with a trailing
  ` - yukicoder` removed; missing or invalid title gives `title_unparsed`.
  Use the shared `Contest` membership, refetch, offline, status, fsck and
  selection machinery. The 50-member selection bound is unchanged;
  `--only` can reduce a larger contest before any member request.

### 8.10 Library Checker

- Token `librarychecker`. Only `https://judge.yosupo.jp/problem/<name>`
  resolves, normalizing HTTP to HTTPS and dropping a trailing slash, query
  and fragment. Names match `[a-z0-9][a-z0-9_]{0,47}` without changing spelling.
  Identity `librarychecker:<name>`, key `librarychecker-<name>`, site layout
  `problems/librarychecker/<name>`. Every other path is `unsupported`
  before requests. No contests, bulk selection or submit URL.
- The frontend host is never requested. Wire hosts are exactly
  `v3.api.judge.yosupo.jp` and `storage.googleapis.com`; the latter is
  restricted to `/v2-prod-library-checker-data-public/`. Each has its own
  permit/cooldown, spacing 2 s, concurrency 1. Redirects are never followed:
  3xx fails with `network{redirect}` or the shared protocol/status rule;
  conditional 304 uses the shared cache rule. A 403 is shared `challenge`.
- First GET `https://v3.api.judge.yosupo.jp/problems/<name>`. A 404
  (including plain `problem not found` without Content-Type) is `not_found`.
  A 200 must contain a UTF-8 JSON object: string `title`, numeric
  `time_limit` in seconds, and `overall_version` / `testcases_version`,
  each 64 lowercase hexadecimal digits. Ignore other members. Invalid JSON,
  missing/mistyped required members or invalid versions gives
  `parser_failure{metadata}`. Content-Type may be absent; if present,
  it must be JSON or text. Collapse title whitespace; empty or over 1024
  bytes gives `title_unparsed`. Convert seconds to positive whole ms
  (2 → 2000, 0.5 → 500); otherwise `limits_unparsed{time_ms}`.
  Memory is unpublished and unavailable without warning. Kind is `batch`.
- Let B = `https://storage.googleapis.com/v2-prod-library-checker-data-public`.
  Next GET `B/v4/files/<name>/<overall_version>/<name>/hash.json`, a JSON
  object mapping file names to SHA-256 hex digests (64 hex digits, either
  case, compared lowercased). Select
  `example_<NN>.in` and `example_<NN>.out` (two or more decimal digits),
  paired by the exact digits, ordered numerically by NN (spelling breaks
  numeric ties), ordinals from 1. Ignore other keys. Missing partners,
  invalid example digests, non-object/invalid JSON or more than 64 examples
  gives `parser_failure{pairing}`. Zero examples gives `no_samples`.
- For each pair, GET
  `B/v4/examples/<name>/<testcases_version>/in/example_<NN>.in`, then
  `.../out/example_<NN>.out`. Use bodies exactly, including absent final
  LF, CR and empty bytes; ignore Content-Type. Verify each SHA-256 against
  hash.json. Mismatch or example 404 gives `parser_failure{integrity}`.
  No samples or checker are published on any such failure.
- Finally GET `B/v4/files/<name>/<overall_version>/<name>/checker.cpp`.
  A 404, body over 1 MiB (within the shared transport cap), or invalid UTF-8
  gives warning `checker_unavailable` and still permits committing samples.
  Shared transport-cap failures remain network failures. Any request's
  `network`, `rate_limited` or `challenge` fails the whole problem.
  Every request uses the shared dispatcher, 200-wire-request budget,
  response cache and offline rules; offline needs every logical response
  cached, including the checker request. Negative 404 responses are not cached.
- Checker publication/refetch is storage §5.8.14, in the sample transaction.
  Never write `[check]`. Successful publication or keeping a checker reports
  `checker = "checker.cpp"` in the problem's JSON object and prints this
  exact human text (also on an unchanged refetch with a checker):

  ```text
  checker.cpp downloaded (testlib). To use it, add to problem.toml:
  [check]
  kind = "checker"
  checker = { sources = ["checker.cpp"], support_files = ["testlib.h"], language = "cpp", profile = "testlib" }
  and put your testlib.h next to it.
  ```

### 8.11 DMOJ

- **Access and identity:** token `dmoj`, exact host `dmoj.ca` only; other DMOJ
  instances are `unsupported`, except laptrinhonline.club (§8.34) and MCPT
  (§8.50), which share this section's parser through the DMOJ fork profile,
  and HUSC (§8.41). dmoj.ca behaviour and
  its fixtures are unchanged. HUSC (§8.41) uses separate fl-theme markup
  parsing while sharing the transport rules. Only `/problem/<code>` resolves, with code
  `[a-z0-9]{1,20}` exactly as written. Shared HTTP-to-HTTPS, trailing slash,
  query and fragment normalization applies. Identity `dmoj:<code>`, key
  `dmoj-<code>`, site location `problems/dmoj/<code>` (flat `problems/<key>`).
  Canonical URL `https://dmoj.ca/problem/<code>`; submit URL
  `https://dmoj.ca/problem/<code>/submit`. Every other path, including
  `/contest/...`, `/problem/<code>/pdf`, `/problem/<code>/submit`, `/problems`,
  `/submissions`, `/user/...` and `/api/...`, is unsupported with zero requests.
  No contests or bulk selection: DMOJ contest tables have no labels.
- **Transport:** shared dispatcher, permit, cache/offline rules and invocation
  budgets; spacing 2 s, concurrency 1. Login prefix `/accounts/login` gives
  `auth_required`; 404 gives `not_found`. Shared Cloudflare markers (including
  `<title>Just a moment...</title>`), 403 or `cf-mitigated: challenge` give
  `challenge`. A redirect to another problem gives `unrecognized{redirect}`.
- **Recognition:** §8.2 applies. Require exactly one `div.problem-title`
  containing one `h2`, exactly one `div.content-description`, and exactly one
  `div.problem-info-entry` for each `span.pi-name` text `Time limit:` and
  `Memory limit:`, each with one `span.pi-value`. Ignore cards within
  `div.problem-lang-limits`. Missing or duplicate required markers give
  `unrecognized{markers}`. Collapse the title h2's whitespace without removing
  a label prefix; empty or over 1024 bytes gives `title_unparsed`.
- **Limits:** time is a number followed by `s` (`2.0s`, `1s`, `0.5s`), converted
  to positive whole milliseconds; otherwise `limits_unparsed{time_ms}`.
  Memory is an integer followed by `K`, `M` or `G`, scaled by 2^10, 2^20 or
  2^30 (DMOJ's `kbsimpleformat`); otherwise `limits_unparsed{memory_bytes}`.
  Shared numeric bounds apply. Per-language limits are ignored.
- **Kind and hints:** statement text containing `this is an interactive problem`
  case-insensitively gives kind `interactive`, no samples and
  `interactive_samples_skipped`. Otherwise kind `batch`. Apply the shared
  English tolerance and multiple-answer phrase tables only to statement text.
- **Samples:** inside `div.content-description`, match the whole collapsed text
  of headings h1–h6 case-insensitively against `Sample Input( <n>)?`,
  `Sample Output( <n>)?` or `Output for Sample Input( <n>)?`. Each heading's next
  element sibling must be a `pre`; use that element's descendants and §7 bytes
  (including the usual `pre > code`). Pair in document order, alternating input
  then output. Numbered headings must be 1, 2, … and equal within each pair;
  unnumbered headings pair by order. Missing pre/output, two inputs, output
  first, mixed numbering, wrong numbers or more than 64 pairs give
  `parser_failure{pairing}`. Explanation headings do not match. No sample
  headings gives zero pairs and `no_samples`, including a PDF-only statement.
- **Fixture provenance:** the synthetic markup follows DMOJ's open-source
  `DMOJ/online-judge` templates `templates/problem/problem.html` and
  `templates/common-content.html`, plus `judge/jinja2/filesize.py` and
  `judge/models/problem.py`. Fixtures are written from scratch. Real-page cases
  are pending: `dmoj.ca` served the collection VM a Cloudflare challenge.

### 8.12 Timus

- **Access and identity:** token `timus`, exact host `acm.timus.ru` only;
  `timus.online` and all other hosts are `unsupported`. Spacing is 2 s,
  concurrency 1 through the shared permit, dispatcher, cache and budgets.
  Login redirects have path prefix `/auth.aspx`; use the shared Cloudflare
  challenge table. No contests, enumeration or bulk selection.
- **Query identity:** only `/problem.aspx` resolves. Read the query before
  normalizing: `num=<n>` is required and `<n>` matches `[1-9][0-9]{3}`
  (1000–9999); optional `space` must equal `1`. Parameter order is free;
  `locale` is ignored. Any other parameter, any repeated parameter (including
  `locale`), missing `num` or another `space` gives `unsupported` with zero
  requests. Every other path, including `/problemset.aspx`, `/submit.aspx`,
  `/status.aspx`, `/print.aspx`, `/forum/...` and contests, is unsupported.
  HTTP becomes HTTPS; fragments are dropped. A trailing slash on the path
  is unsupported.
- **Canonical URLs:** identity `timus:<n>`, key `timus-<n>`, site location
  `problems/timus/<n>` (flat `problems/timus-<n>`). Send the request exactly to
  `https://acm.timus.ru/problem.aspx?space=1&num=<n>` without `locale`, for
  English statements. This canonical URL **keeps its query** in cache keys,
  provenance `url`/`final_url` and page identity checks (§8.1). A redirect to
  another number gives `unrecognized{redirect}` without following it.
  Submit URL: `https://acm.timus.ru/submit.aspx?space=1&num=<n>`.
- **Charset and recognition:** real pages declare UTF-8 in both header and
  meta. The shared §7 step 1 rule stays UTF-8 only, otherwise
  `unsupported{charset}`; Windows-1251 is obsolete. Require exactly one
  `div.problem_content`, containing exactly one each of `h2.problem_title`,
  `div.problem_limits` and `div#problem_text`. Required markers must also be
  unique in the document. HTML tag names are lowercased by the parser, so
  uppercase served tags work; class matching is exact. Missing/duplicate
  required markers give `unrecognized{markers}`. A 200 with no
  `div.problem_content` and a `div` whose collapsed text is exactly
  `Problem not found` is `not_found`.
- **Metadata:** collapse title text and remove a leading `<n>. ` only for
  the requested number. Limits use text with `<br>` as a separator:
  `Time limit: <number> second` or `seconds`, decimal seconds converted to
  whole ms, and `Memory limit: <number> MB` (MB = 2^20). An invalid value or
  fractional ms gives the corresponding `limits_unparsed{time_ms}` or
  `limits_unparsed{memory_bytes}` warning. Statement text containing
  `interactive problem` case-insensitively gives interactive kind, zero
  samples and `interactive_samples_skipped`; otherwise batch. Use the shared
  English tolerance/multiple-answer hint tables on statement text.
- **Samples:** every `table.sample` in `div#problem_text`, in document order.
  Each table starts with exactly two `th`, collapsed texts `input`, `output`,
  followed by one or more rows of exactly two `td`, each containing exactly
  one `pre`. Pair rows in order across tables, ordinals from 1; canonical
  bytes follow §7, including a final LF when needed. Bare rows and HTML5
  row groups are accepted. Other shapes (including missing/extra cells or
  pre elements, wrong headers or header-only tables), or more than 64 pairs,
  give `parser_failure{pairing}`. No sample table gives zero pairs and
  `no_samples`. Samples outside the statement do not participate.
- **Fixtures:** `tests/fixtures/sites/timus/` is written from scratch;
  binary-sensitive bodies containing CR are protected by `.gitattributes`.

### 8.13 Project Euler

- Token `projecteuler`, exact host `projecteuler.net`; only `/problem=<n>`
  resolves to a problem, where `<n>` matches `[1-9][0-9]{0,3}`. Query and
  fragment are dropped. No trailing slash or extra path components.
  Identity `projecteuler:<n>`, key `projecteuler-<n>`, site location
  `problems/projecteuler/<n>`, canonical and submit URL
  `https://projecteuler.net/problem=<n>`. All other hosts and paths,
  including `/archives`, `/minimal=<n>`, `/resources/...`,
  `/project/resources/...`, `/news` and `/recent`, are `unsupported{url}`
  before any request. No contest or bulk selection.
- Spacing 5 s, concurrency 1. Login redirect prefix `/sign_in` gives
  `auth_required` without following. `401` and `403`, a `title` containing
  `security verification` case-insensitively, or the shared Cloudflare
  markers (CSES §8.5) give `challenge` and persist the usual cooldown.
  The `401` exception is applied at headers, before reading the body.
- Unknown task: `404`, or a `div#content` whose collapsed text contains
  `problem not accessible` case-insensitively, gives `not_found`.
  Challenge classification has priority over unknown-task markers.
- Required markers: one `div#content` containing exactly one `h2`, exactly
  one `div.problem_content`, and exactly one `h3` whose collapsed text
  starts with `Problem ` and a decimal number. That complete leading number
  must equal the request; mismatches, missing or duplicate markers give
  `unrecognized{markers}`. Other `h3` headings are ignored.
- Title is the collapsed content `h2` text, with the shared empty/1024-byte
  availability rule. No published time or memory limits: both unavailable,
  without warnings (§8.1).
- Problems are **answer-only**: the result is a single value, no program is
  judged. Use the existing `output_only` kind; no new `answer` kind is
  introduced. Samples are always `[]` with `no_samples`, including pages
  with illustrative examples. Never fetch images or linked data files.
- Fixtures: synthetic cases for every response class, plus private
  real-page excerpts (§9.1) of three problem pages collected on 2026-12-24
  (robots.txt `404`, pages `200`). On 2026-12-19 the same requests had
  returned `401` with a Security Verification bot check, which stays
  classified `challenge`. No real not-found or challenge page is in the
  corpus.

### 8.14 QOJ

- **Access and identity:** token `qoj`, exact host `qoj.ac` only. Courtesy
  spacing 2 s, concurrency 1, login path prefix `/login`. Never request
  `/games/`, `/submission/` or `/hack/` (robots.txt disallows them).
  Only `/problem/<n>` is supported, where `<n>` matches `[1-9][0-9]{0,6}`.
  All other paths, including contests, statistics, statement subpaths,
  `/download.php` and submissions, are `unsupported{url}` with zero requests.
  Identity `qoj:<n>`, key `qoj-<n>`, site location `problems/qoj/<n>`, flat
  location `problems/qoj-<n>`. Canonical and submit URL both
  `https://qoj.ac/problem/<n>`; QOJ submits on the problem page.
  QOJ contest dashboards require login (observed `/contest/4937` returning
  302 to `//qoj.ac/login` on 2026-12-19); contest selection remains unsupported.
  Universal Cup public dashboards use `contest.ucup.ac` (§8.21).
- **Page request:** GET the canonical URL; 404 gives `not_found`.
  Require exactly one each of `h1.page-header`, `div.uoj-content` and
  `div#tab-statement`; missing or duplicate markers give
  `unrecognized{markers}`. Collapse title whitespace; strip a leading
  `#<n>. ` only when the number matches. In `div.uoj-content`, collapsed
  `span.badge` texts `Time Limit: <num> s` and `Memory Limit: <num> MB`
  provide limits. Decimal arithmetic must yield whole milliseconds and
  bytes (MB = 2^20); otherwise warn `limits_unparsed{time_ms}` or
  `limits_unparsed{memory_bytes}`. Other badges do not affect limits.
- **Submission kind:** deduplicate the suffixes `<x>` of the
  `div.form-group` placeholders with id `form-group-answer_<x>` inside the
  form in `#tab-submit-answer` (the page builds the file inputs with
  scripts; real pages carry only these placeholders). Exactly one distinct nonempty
  suffix is required; none or more than one means `unsupported{kind}`
  (including multi-file `config`, `input_test`, `output_test` submissions),
  even with an interactive badge. For QOJ only, a `span.badge` inside
  `div.uoj-content` whose collapsed text is exactly `Interactive`
  (case-sensitive) means `interactive`, samples `[]` and warning
  `interactive_samples_skipped`. Do not request the attachments ZIP or warn
  `no_samples`, whether or not its link exists: exactly one page exchange.
  Otherwise kind is `batch`; green badges with other text and lower-case
  `interactive` do not qualify. The observed marker is
  `span.badge.badge-success` beside the limit/total-points badges (six
  interactive pages collected 2026-12-24). The PDF iframe `#statements-pdf`
  is neither requested nor parsed.
- **Batch attachments:** require exactly one
  `a[href="/download.php?type=problem&id=<n>"]`. Otherwise return the parsed
  problem with `no_samples` and stop. GET that URL; follow exactly one
  `302` to `https://qoj.ac/cached-downloads/<64 hex>/<64 hex>`, with no
  query or fragment. Any other redirect status, target or additional hop
  gives `unrecognized{redirect}` before following it. The final response
  must be 200 with bytes starting `PK\x03\x04`, otherwise
  `parser_failure{attachment}`. Apply a 32 MiB wire and decoded body cap
  through the shared caps machinery, without changing other requests.
  Overflow gives `unsupported{attachment_too_large}` and the message
  “the samples archive is too large; add the tests manually (cpf test add)”.
  Online, conditional and offline requests use the same identity and caps.
- **ZIP structure (pure, bounded):** find the end-of-central-directory
  record within the last 64 KiB + 22 bytes, validate its comment length,
  then parse the central directory. Reject ZIP64, multi-disk, flag bit 0
  encryption, methods other than stored (0) and raw deflate (8), and more
  than 10 000 entries. Reject local/central disagreements in name, method
  or flags; when bit 3 is clear also require matching sizes and CRC.
  Data-descriptor entries are accepted, with or without descriptor signature,
  and their descriptor CRC and sizes must agree. Reject overlapping local
  entry ranges, out-of-bounds records, and CRC/size mismatches after reading.
  Structural failures are `parser_failure{attachment}`. Use the existing
  pinned `flate2` raw inflater and `flate2::Crc`; no ZIP dependency.
- **Names and selection:** bit 11 names must be valid UTF-8; without it
  accept only the ASCII subset of CP437. Names are compared as strings,
  never interpreted or used as paths. Skip names ending `/`. Consider only
  basenames matching `^(?P<stem>.*?)(?P<k>[0-9]{1,4})\.in$` after the last `/`.
  Require exactly one `<stem><k>.ans` or `<stem><k>.out` in the same
  directory for each input. All pairs must share one `(directory, stem)`
  group. Multiple groups, absent or multiple partners, duplicate numeric
  `k`, or more than 64 pairs give `parser_failure{pairing}`. Sort by numeric
  `k`; zero pairs gives `no_samples`.
- **Inflation bounds and bytes:** before inflating anything, each selected
  entry must declare an uncompressed size ≤ shared `DECODED_CAP` (8 MiB),
  and selected sizes total ≤ 64 MiB. Overflow gives
  `unsupported{sample_too_large}` and “a sample in the archive is too large;
  add the tests manually (cpf test add)”. Unselected entries are never
  inflated; no non-sample contents are parsed or written. Inflate with a
  hard output bound, stopping at declared size + 1; verify final size and
  CRC-32. Pass the exact inflated bytes to storage without §7 transforms.
- **Fixtures:** synthetic `tests/fixtures/sites/qoj/`, reproducibly built
  by `scripts/qoj_fixtures.py`; archive and CR-bearing bodies are `-text`.

### 8.15 AOJ (Aizu Online Judge)

- Token `aoj`. On `onlinejudge.u-aizu.ac.jp`, accept `/problems/<id>`,
  `/courses/<…>/<id>`, `/challenges/sources/<…>/<id>` and
  `/challenges/search/<…>/<id>`; the final component is the problem id.
  Also accept `judge.u-aizu.ac.jp/onlinejudge/description.jsp?id=<id>`
  (exactly one `id` query member). HTTP, a trailing slash, other query
  members and fragments do not change identity. Every other host/path is
  `unsupported` before any request. No contests or bulk selection.
- Native ids match `[0-9A-Za-z][0-9A-Za-z_]{0,31}`, case-sensitive.
  Identity `aoj:<id>`, key `aoj-<id>`, site location `problems/aoj/<id>`
  (flat `problems/aoj-<id>`). Preserve case and apply the existing workspace
  case-collision rules. Canonical URL:
  `https://onlinejudge.u-aizu.ac.jp/problems/<id>`.
- Two logical GETs, using separate 2 s, concurrency-1 host permits.
  Never request either frontend host and never follow redirects.
  First GET `https://judgeapi.u-aizu.ac.jp/resources/descriptions/en/<id>`.
  Require a JSON object with string `problem_id` equal to `<id>`, numeric
  `time_limit` (seconds), numeric `memory_limit` (KB) and string `html`.
  Malformed JSON, missing/mistyped members or a mismatched id give
  `parser_failure{metadata}`; 404 gives `not_found`.
- Parse the statement HTML. Title is collapsed text of its first `h1`
  (HTML tag case ignored); absent/empty/overlong gives `title_unparsed`.
  Convert time to whole milliseconds and memory KB × 1024 to whole bytes,
  with shared positive exact-integer bounds; unrepresentable limits warn
  `limits_unparsed{time_ms}` / `limits_unparsed{memory_bytes}`.
  Statement text containing `reactive` or `interactive problem`, ignoring
  case, means `interactive`, samples `[]`, and
  `interactive_samples_skipped`; omit the second request. Otherwise `batch`.
  Apply the shared English tolerance and multiple-answer tables to statement text.
- Second GET `https://judgedat.u-aizu.ac.jp/testcases/samples/<id>`.
  Require a JSON array of objects with string `problemId` equal to `<id>`,
  integer `serial` and strings `in`, `out`. Sort by serial, requiring
  exactly 1 through N without gaps or repeats. Any malformed shape, id
  mismatch, invalid serial or more than 64 pairs gives
  `parser_failure{pairing}`. `[]` warns `no_samples`. Preserve the exact
  UTF-8 string bytes without §7 transforms. Provenance describes request 1;
  both logical requests use the shared cache, offline mode and invocation budget.
- Shared challenge/403/429 classification and durable cooldowns apply on
  both hosts. Fixtures in `tests/fixtures/sites/aoj/` are synthetic, following
  [the documented API](https://developers.u-aizu.ac.jp/) as used by
  online-judge-tools' `onlinejudge/service/aoj.py`. The samples host answered
  from the development network; the description host refused its TLS handshake,
  so no real description fixture is claimed. CR-bearing bodies are `-text`.

### 8.16 LibreOJ

- Token `loj`. Exact frontend host `loj.ac`, paths `/p/<n>` and
  `/problem/<n>` only. The shared HTTP-to-HTTPS, trailing slash, query and
  fragment normalization applies. `<n>` matches `[1-9][0-9]{0,6}`.
  Everything else gives `unsupported` with zero requests; no contests or bulk.
  Identity `loj:<n>`, key `loj-<n>`, site location `problems/loj/<n>`
  (flat `problems/loj-<n>`), canonical `https://loj.ac/p/<n>` and submit URL
  `https://loj.ac/p/<n>/submit`.
- Wire host `api.loj.ac` only; never request the frontend. Courtesy 2 s,
  concurrency 1. Its robots.txt has no rules (observed 2026-12-19).
  One logical, read-only POST to
  `https://api.loj.ac/api/problem/getProblem`, with
  `Content-Type: application/json`. Body, exactly, keys in this order,
  `<n>` a JSON number, no whitespace or final LF:

  ```json
  {"displayId":<n>,"localizedContentsOfLocale":"en_US","tagsOfLocale":"en_US","samples":true,"judgeInfo":true,"judgeInfoToBePreprocessed":true,"statistics":false,"discussionCount":false,"permissionOfCurrentUser":false,"lastSubmissionAndLastAcceptedSubmission":false}
  ```

  No redirects followed. Shared caps, retries, challenge/403/429 handling,
  cooldowns, budget, cache and offline rules apply. Success and API errors
  arrive as HTTP `201`; preserve that status in online provenance.
- Require a JSON object. Malformed JSON or a non-object gives
  `parser_failure{metadata}`. An `error` member equal to `"NO_SUCH_PROBLEM"`
  gives `not_found`; every other error value gives `parser_failure{metadata}`.
  `meta.displayId` must be an integer equal to `<n>`; otherwise
  `unrecognized{redirect}`. Classify these before cache publication so
  `not_found` and identity mismatches evict only the current body's key.
- `meta.type` `Traditional` means `batch`; `Interaction` means `interactive`,
  samples `[]` and `interactive_samples_skipped`, ignoring sample fields.
  `SubmitAnswer`, unknown or missing types give `unsupported{kind}`.
- Collapse `localizedContentsOfLocale.title`, accepting whatever locale is
  returned. Missing, non-string, empty or overlong titles give `title_unparsed`.
  `judgeInfo.timeLimit` is integer milliseconds; `memoryLimit` is integer MB
  times 2^20. Apply shared positive exact-integer bounds; missing or invalid
  values warn `limits_unparsed{time_ms}` / `limits_unparsed{memory_bytes}`.
  `judgeInfo.checker.type` `custom` warns `multiple_answers_hint`; `floats`
  warns `tolerance_hint`; other values add no hint. No checker is downloaded
  or configured.
- Batch `samples` must be an array of at most 64 objects, each containing
  string `inputData` and `outputData`; missing/mistyped members or a missing,
  non-array or oversized array give `parser_failure{pairing}`. Preserve array
  order, with ordinals from 1. `[]` warns `no_samples`. Use each string's exact
  UTF-8 bytes and only §7's final-LF rule: empty stays empty, otherwise append
  LF only when the last byte is not LF. No HTML or newline normalization.
- Synthetic fixtures in `tests/fixtures/sites/loj/` follow real responses
  collected 2026-12-19; rebuild with `scripts/loj_fixtures.py`. CR-bearing
  bodies are `-text`. Replay matches the exact method and request body.

### 8.17 UOJ

- **Access and identity:** token `uoj`, exact host `uoj.ac` only, courtesy
  spacing 2 s, concurrency 1, login path prefix `/login`. Never request
  `/submission/` or `/hack/` (robots.txt disallows them). Only
  `/problem/<n>` is supported, with `<n>` matching `[1-9][0-9]{0,6}`.
  HTTP, a trailing slash, query and fragment normalize to the canonical URL
  `https://uoj.ac/problem/<n>`, also the submit URL. Identity `uoj:<n>`,
  key `uoj-<n>`, site location `problems/uoj/<n>`, flat location
  `problems/uoj-<n>`. All other paths, including contests, statement
  subpaths, downloads, submissions and hacks, give `unsupported{url}`
  before any request. No contests or bulk selection.
- **Page:** GET the canonical URL; HTTP 404 gives `not_found`, including
  the real title `404 - Universal Online Judge`. Require one each of
  `h1.page-header` and `div#tab-statement`, and exactly one
  `article.uoj-article` inside that statement. A PDF-only statement may
  instead contain exactly one `iframe#statements-pdf` and no article;
  an empty article alongside that iframe is also accepted. Missing or
  duplicate required markers give `unrecognized{markers}`. Collapse title
  whitespace; strip `#<n>. ` only when its number matches the identity.
  Empty or overlong titles warn `title_unparsed`.
- **Limits:** UOJ has no limit badges. Only exact `strong` label text
  `时间限制` or `空间限制` inside the article counts. Each label must occur
  exactly once and its immediately following text sibling, trimmed at its
  edges, must be `：$<number>\texttt{<unit>}$`. Time accepts `s` or `ms`,
  with a positive decimal number; memory accepts integer `MB` or `GB`
  (2^20 or 2^30 bytes). Use exact arithmetic and the shared positive
  integer bounds; fractional milliseconds are unavailable. Every other
  shape, missing/duplicate labels, or a PDF without prose limits warns
  `limits_unparsed{time_ms}` / `limits_unparsed{memory_bytes}` and makes
  that field unavailable. Do not infer limits from other prose or badges.
- **Kind:** use the shared QOJ submission placeholder rule (§8.14): exactly
  one distinct nonempty answer suffix means `batch`; otherwise
  `unsupported{kind}`. Real UOJ problem 1 uses `form-group-answer_answer`.
  No reliable interactive marker exists, so detection is not attempted.
- **Samples:** exactly one
  `a[href="/download.php?type=problem&id=<n>"]` enables the second logical
  GET to `https://uoj.ac/download.php?type=problem&id=<n>`. With no unique
  link return `no_samples` and stop. Accept a direct HTTP 200 ZIP, or the
  QOJ one-hop HTTP 302 shape `/cached-downloads/<64hex>/<64hex>` on
  `uoj.ac` only, without query or fragment. Reject any other status/target
  or additional redirect as `unrecognized{redirect}` before following it.
  The final body must be HTTP 200 and start `PK\x03\x04`; otherwise
  `parser_failure{attachment}`. Never request the separate
  `/download/problem/<n>/attachment.zip` button or any PDF iframe.
- **Shared archive contract:** use §8.14's ZIP structure, name decoding,
  sample selection/pairing, numeric ordering, inflation/CRC checks and exact
  raw sample bytes unchanged, through the same implementation. Its 32 MiB
  wire/decoded archive caps, 8 MiB selected-entry cap, 64 MiB selected total,
  64-pair cap, zero-pair `no_samples`, refusal classes and manual-test
  guidance all apply. Non-sample entries are never inflated or written.
  Online, revalidated and offline reads use the same archive caps and
  final-URL validation. Page and archive have separate cache entries;
  provenance describes the page. No partial samples are published on failure.
- **Fixtures:** synthetic `tests/fixtures/sites/uoj/`, reproducible with
  `scripts/uoj_fixtures.py`, based on page shapes collected 2026-12-19.
  Bodies and archives use `-text` to preserve CR and raw ZIP bytes.

### 8.18 USACO

- **Access and identity:** token `usaco`, exact host `usaco.org`, courtesy
  spacing 2 s and concurrency 1. Accept HTTP and normalize to HTTPS.
  Only `/index.php?page=viewproblem2&cpid=<n>` identifies a problem, where
  `<n>` matches `[1-9][0-9]{0,5}`. Both query parameters are required,
  in either order, with no extra or repeated parameters. Drop fragments.
  All other paths/pages, including results, training and `page=viewproblem`
  without the `2`, are `unsupported{url}` before any request. No contests
  or bulk selection. Identity `usaco:<n>`, key `usaco-<n>`, site location
  `problems/usaco/<n>`, flat location `problems/usaco-<n>`. Canonical URL
  `https://usaco.org/index.php?page=viewproblem2&cpid=<n>`. Preserve that
  query in requests, cache keys, provenance and redirect identity checks.
  No submit URL.
- **Recognition:** one logical GET. Require exactly one `div.panel`,
  containing exactly two `h2` descendants, and exactly one `div.problem-text`.
  The panel must precede the statement in document order; containment is
  not required. Real pages place them as siblings, with possible elements
  between them.
  The unknown-cpid HTTP 200 shape has neither panel nor problem text:
  exactly one `div.content` contains a logo link (one `img` child)
  followed by `div.navbar`, then optional `br` elements and at most one
  `script`. Compare its collapsed text with the navbar text while ignoring
  script text; extra text or any other element fails closed. Both the
  redirect-script stub and the legacy logo/navbar-only stub are `not_found`;
  other missing/duplicate required markers are `unrecognized{markers}`.
  Use the shared English challenge marker table before recognition.
- **Title and limits:** collapse the second panel `h2`; remove a leading
  `Problem <k>. ` only when `<k>` consists of decimal digits. Apply the
  shared empty/1024-byte title rule. Neither limit is normally published:
  both are unavailable without warnings. In statement text only, a
  case-insensitive `time limit (for this problem )?is <num>s` supplies time,
  with `<num>` an unsigned integer or decimal. Convert exactly to positive
  integral milliseconds within the shared numeric bound; invalid values
  or repeated matching sentences leave time unavailable and warn
  `limits_unparsed{time_ms}`. Memory remains unavailable without warnings.
- **I/O:** modern `div.prob-in-spec h4` uses
  `INPUT FORMAT (input arrives from the terminal / stdin):`; output uses
  the corresponding terminal/stdout format. Kind is `batch`. An input or
  output spec heading beginning `INPUT FORMAT (file ` or
  `OUTPUT FORMAT (file ` (case-insensitive), such as `paint.in`/`paint.out`,
  supplies the literal file name: remove exactly the heading's final `):`.
  Preserve the name's case; `file ` is case-insensitive. Terminal/stdin/stdout
  forms stay standard. Apply the configuration §6.2 name and collision-key
  validator; invalid names give `unsupported{file_io}` before publication.
  Creation records only file sides under `[config] io`; refetch warns on a
  difference without editing it, including placeholders (S §5.8.4).
- **Samples:** inside problem text, each collapsed `h4` `SAMPLE INPUT:`
  must have `pre.in` as its next element sibling, followed in DOM order by
  `h4` `SAMPLE OUTPUT:` with next element sibling `pre.out`. Alternate
  input/output pairs in order; comments and whitespace between siblings
  are harmless. Missing/wrong/interposed elements, output before input,
  repeated inputs, unpaired inputs, unclaimed `pre.in`/`pre.out`, reused
  blocks and more than 64 pairs are `parser_failure{pairing}`. Apply §7
  HTML canonical bytes (including HTML5's single initial newline removal).
  Existing empty sides are valid. No samples gives `no_samples`.
  Apply the shared English tolerance and multiple-answer hint tables.
- **Fixtures:** synthetic `tests/fixtures/sites/usaco/`, based on page
  shapes collected 2026-12-19; no live requests in conformance tests.

### 8.19 Luogu

- **Access and identity:** token `luogu`, host `www.luogu.com.cn`; accept
  `luogu.com.cn` and normalize to `www.`. Courtesy spacing 2 s, concurrency 1.
  Only `/problem/<pid>` is supported, with case-sensitive
  `[A-Z][A-Za-z0-9_]{1,31}` ids. Normalize HTTP, trailing slash, query and
  fragment by the shared URL rules. All other paths, including `/record`,
  `/recordnew`, `/paste`, contests, lists and login, are `unsupported{url}`
  before any request. The robots-disallowed record and paste paths are never
  requested, including redirect targets. Login redirects to `/auth/login`
  give `auth_required`. No contests or bulk selection.
  Identity `luogu:<pid>`, key `luogu-<pid>`, site location
  `problems/luogu/<pid>`, flat location `problems/luogu-<pid>`.
  Canonical URL `https://www.luogu.com.cn/problem/<pid>`; submit URL
  `https://www.luogu.com.cn/problem/<pid>#submit`. Mirrored ids such as
  `CF1A` and `AT_abc300_a` remain Luogu identities with their case preserved.
- **Recognition:** one logical GET. Parse the whole page as UTF-8 HTML, then
  require exactly one `script#lentille-context` with `type="application/json"`;
  absent/duplicate scripts or a wrong type give `unrecognized{markers}`.
  Parse the script text as JSON; malformed JSON gives
  `parser_failure{metadata}`. `template = "error"` with integer `status = 404`
  gives `not_found`, as does HTTP 404. Other templates, including other error
  statuses, give `unrecognized{markers}`. Require `template = "problem.show"`
  and a `data.problem` object whose string `pid` equals the requested id;
  a missing/mismatched pid gives `unrecognized{redirect}`. Shared challenge
  classification runs first. All shared body caps, cooldowns and cache rules
  apply, including the ordinary cap failure for oversized JSON bodies.
- **Metadata:** collapse `data.problem.name` with the shared title rules.
  `limits.time` and `limits.memory` are nonempty integer arrays: take each
  maximum, time in milliseconds and memory in KB multiplied by 1024. Every
  entry and converted value must be positive and at most 2^53. Missing,
  empty, noninteger, invalid or overflowing arrays leave that field
  unavailable and warn `limits_unparsed{time_ms|memory_bytes}`.
  Kind is `batch`: neither the problem `type` nor prose supplies a reliable
  interactive marker, so interactive detection is not attempted.
- **Samples and hints:** `data.problem.samples` must be an array of at most
  64 two-element string arrays. Preserve array order and each string's UTF-8
  bytes, applying only §7's final-LF rule. Preserve CR, NBSP, entities,
  markup-like strings, leading LF and extra terminal LF; empty strings are
  valid. Missing/mistyped samples, malformed pairs or more than 64 pairs
  give `parser_failure{pairing}`; an empty array gives `no_samples`.
  Scan string fields `content.description`, `content.formatO` and
  `content.hint` only, when present. Use the shared English tolerance and
  multiple-answer tables, extended with `误差`, `绝对误差`, `相对误差`,
  `任意一组` and `任意一种`. Hints only warn and never select a checker.
- **Fixtures:** synthetic `tests/fixtures/sites/luogu/`, following real page
  shapes collected 2026-12-19; rebuild with `scripts/luogu_fixtures.py`.
  CR-bearing replay bodies use `-text`.

### 8.20 Szkopuł

- **Access and identity:** token `szkopul`, exact host `szkopul.edu.pl`,
  courtesy 2 s and concurrency 1. Only `/problemset/problem/<key>/site/`
  with no query or exactly `?key=statement` selects a problem. Keys match
  `[A-Za-z0-9_-]{1,32}`, case-sensitive. Identity `szkopul:<key>`, key
  `szkopul-<key>`, site location `problems/szkopul/<key>`, flat location
  `problems/szkopul-<key>`. Canonical URL:
  `https://szkopul.edu.pl/problemset/problem/<key>/site/?key=statement`.
  The bare URL's 302 preserves identity. PDF `/statement/`, submissions,
  submit, contests `/c/...`, problemset lists and all other URLs are
  `unsupported` with zero requests. No submit URL or bulk selection.
- **Recognition:** parse the whole response as §7 HTML; require exactly one
  `div.problem-title` containing exactly one `h1`, and one `div.nav-content`.
  Challenge markers precede login markers (`form#login-form`); `/login`
  redirects are `auth_required`, never followed. HTTP 404 on the first
  request is `not_found`. Inside nav-content require exactly one statement
  kind: `object[type="application/pdf"]` with data exactly
  `/problemset/problem/<key>/statement/`, or an inline `div` with
  `width="100%" height="800px"`. Missing/ambiguous markers are
  `unrecognized{markers}`. Attachments and PDFs are never requested or parsed.
- **Language and budget:** request the canonical page with fixed
  `Accept-Language: pl`. Only if it is PDF, request the same URL with fixed
  `Accept-Language: en`. Use the first HTML statement found, retaining its
  title, samples and limits as served. English-request HTML adds
  `statement_language{en}` even if its content remains Polish. Both PDF
  gives batch, empty samples, `statement_pdf` and `no_samples`, using the
  Polish page's metadata/provenance. English HTML uses English-response
  provenance. One or two logical requests; shared wire caps, budgets,
  redirects and retry rules still apply. Language headers are part of the
  cache key and replay matching (§6, §9.2), fixed for every hop/retry.
- **Title and limits:** collapse the problem-title h1, remove trailing
  ` (<short>)` only when short matches `[a-z0-9]{1,10}` (independent of the
  URL key), then leading `Zadanie ` or `Task `. Empty or >1024-byte titles
  warn `title_unparsed`. In HTML, a single `h3` with
  `Limit pamięci: <n> MB` or `Memory limit: <n> MB` supplies memory bytes
  using MB = 2^20. An absent limit is unavailable without warning; a
  present malformed/nonpositive/overflow memory limit warns
  `limits_unparsed{memory_bytes}`. Time is unpublished and unavailable
  without warning. Kind is batch; no checker inference.
- **Samples:** headings may remain Polish on an English page. Scan label
  paragraphs and their `b`/`strong` children in document order, counting a
  nested matching label only once. Collapsed label text matches these
  case-insensitive anchored patterns:
  input `^(natomiast |a |zaś )?dla (danych|danych wejściowych)\s*:?$`
  or `^(and )?for the input( data)?\s*:?$`; answer
  `^(poprawną odpowiedzią|poprawnym wynikiem|prawidłową odpowiedzią|prawidłowym wynikiem) jest\s*:?$`
  or `^the correct (result|answer|output) is\s*:?$`.
  Each label's next element sibling must be `pre`; for a nested label it
  may instead follow the enclosing paragraph. Pair input then answer and
  apply §7 canonical bytes, preserving served trailing spaces and empty
  sides. A missing pre, answer before input, two inputs or trailing input
  discards every pair and warns `samples_unparsed`, `no_samples`;
  record the problem anyway. No recognized labels gives `no_samples` alone.
  More than 64 pairs is `parser_failure{too_many_samples}` (§7).
- **Fixtures:** synthetic `tests/fixtures/sites/szkopul/`, based on OIOIOI
  page shapes collected 2026-12-19; rebuild with `scripts/szkopul_fixtures.py`.
  CR-bearing bodies use `.gitattributes -text`. The PDF endpoint never
  appears as a requested exchange.

### 8.21 Universal Cup

- **Access and identity:** token `ucup`, exact host `contest.ucup.ac` only.
  Courtesy spacing 2 s, concurrency 1, login prefix `/login`. Never request
  `/games/`, `/submission/` or `/hack/` (robots.txt disallows them).
  Accept `/contest/<c>/problem/<p>` and `/contest/<c>`, with both numbers
  matching `[1-9][0-9]{0,6}`. Other paths are `unsupported{url}` with zero
  requests. The shared URL normalization rules apply. Problem identity is
  `ucup:<p>`, key `ucup-<p>`; contest identity is `ucup:<c>`, key `ucup-<c>`.
  Site locations are `problems/ucup/<p>` and `contests/ucup/<c>`; flat
  locations are `problems/ucup-<p>` and `contests/ucup-<c>`.
  Canonical problem URL is `https://contest.ucup.ac/contest/<c>/problem/<p>`;
  retain `<c>` as request context. Fetching the same problem through another
  contest updates its `url` while retaining identity, as on AtCoder.
  Submit prints the stored canonical problem URL after validating its identity.
- **Shared QOJ implementation:** this host runs the QOJ software. Reuse
  §8.14's content/statement markers, badges, submission placeholder
  classification, warnings, ZIP reader, selected-entry rules, exact raw
  bytes, integrity checks and caps through a host parameter. Do not copy the
  problem parser. `form-group-answer_answer` is one distinct answer suffix
  and means batch. The document title is not the problem title. Never request
  the PDF iframe or write other attachment contents.
- **Problem header and title:** require exactly one `div.page-header` and
  exactly one `h1.text-center` descendant inside it; missing or duplicate
  markers give `unrecognized{markers}`. Ignore the stage heading and the
  site's banner `h1` elements. Collapse the centered heading's text, then
  remove `<label>. ` only when the label is a letter optionally followed by
  digits (`[A-Z][0-9]{0,3}`) and the remaining name is non-empty; otherwise
  keep the whole text. Apply the shared empty/1024-byte `title_unparsed`
  handling. Plain UOJ/QOJ `/problem/<n>` pages retain `h1.page-header` and
  their existing numeric title-prefix rule.
- **Attachments:** the exact anchor is
  `a[href="/download.php?type=problem&id=<p>&contest_id=<c>"]`.
  GET it on `contest.ucup.ac`. Accept a direct 200 ZIP, or §8.14's single
  302 cached-download shape on this same host. All other statuses, targets
  and extra hops use the QOJ failures. The 32 MiB wire/decoded archive cap,
  8 MiB per selected file and 64 MiB selected total are unchanged, including
  cache reads and revalidation. Page and archive cache entries are separate;
  provenance describes the problem page. Each problem costs two logical
  requests when an attachment exists, or one otherwise.
- **Contest dashboard:** GET `https://contest.ucup.ac/contest/<c>` once.
  Select the unique `table` whose `thead` header cells have exactly the
  collapsed texts `#` and `Problem`, in that order. Zero or several matching
  tables give `unrecognized{markers}`. Ignore other tables, including the
  notifications and questions tables. Read direct `tbody` rows in document order;
  the first `td` gives the collapsed label matching `[A-Z][A-Z0-9]{0,3}`.
  Invalid or absent labels give `parser_failure{label}`. The second `td`
  contains exactly one anchor whose href must be the literal same-contest
  `/contest/<c>/problem/<p>` with a valid problem number; foreign hosts,
  other contests, query/fragment/extra path or missing/multiple links give
  `parser_failure{member}`. Duplicate labels or identities give
  `parser_failure{duplicate}`. Parsing more than 10 000 members gives
  `parser_failure{too_many}`; selection's 50-member bound applies afterward.
  An empty recognized table is a valid empty contest. The title is the
  collapsed document-title prefix before ` - Dashboard`, at most 1024 bytes;
  missing, duplicate, empty or malformed titles warn `title_unparsed`.
- **Selection and availability:** use the shared contest membership,
  `--only` validation/deduplication/order, 50-member selected bound, invocation
  budgets, refetch and offline paths. A 51-member selection is refused after
  the single dashboard request, before member requests or publication;
  `--only` can reduce it. Login redirects are `auth_required` and never
  followed. Dashboard text containing `contest has not started` or
  `contest is not started` gives `not_available`. HTTP 404 gives `not_found`.
- **Fixtures:** synthetic `tests/fixtures/sites/ucup/`, rebuilt by
  `scripts/ucup_fixtures.py` using the shared QOJ ZIP writer; page shapes
  follow public observations collected 2026-12-19. Archive and CR-bearing
  bodies use `.gitattributes -text`. The dashboard has 14 distinct members;
  the sample ZIP mixes stored and raw-deflate entries with distinct pairs.

### 8.22 Baekjoon

- **Access and identity:** token `boj`, host `acmicpc.net`; normalize
  `www.acmicpc.net` to the bare host before requesting (the live site redirects
  www to bare). Courtesy spacing 2 s, concurrency 1, login prefix `/login`.
  Accept only `/problem/<n>`, with `<n>` matching `[1-9][0-9]{0,5}`.
  Shared scheme/query/fragment normalization applies; a trailing slash is not
  part of this path. Every other path is `unsupported{url}` with zero requests,
  including robots-disallowed `/status`, `/submit`, `/search`,
  `/contest/problem` and `/problem/status`. Never request login or submit.
  Identity `boj:<n>`, key `boj-<n>`, site location `problems/boj/<n>` and flat
  location `problems/boj-<n>`. Canonical URL
  `https://acmicpc.net/problem/<n>`; submit prints
  `https://acmicpc.net/submit/<n>`. No contests or bulk selection.
- **Page and metadata:** one GET. HTTP 404 is `not_found`. Shared login,
  challenge, caps, cooldown and cache rules apply. Require exactly one
  `span#problem_title`; collapse its text, warning `title_unparsed` if empty
  or longer than 1024 UTF-8 bytes. `table#problem-info` headers identify the
  time (`시간 제한`) and memory (`메모리 제한`) columns by collapsed text,
  independent of order. Read the first body row. The leading decimal number
  in the time cell, followed by `초`, gives seconds × 1000; ignore following
  notes such as `(추가 시간 없음)`. Memory uses MB × 2^20. Missing table,
  column or unparsed value warns `limits_unparsed{time_ms}` or
  `limits_unparsed{memory_bytes}` and leaves only that field unavailable.
- **Kinds and labels:** inspect only `span.problem-label` elements.
  `problem-label-spj` adds `multiple_answers_hint`; multilang has no effect.
  `problem-label-interactive` means interactive: samples are empty and warn
  `interactive_samples_skipped`. The interactive class is assumed and covered
  synthetically; other shapes follow real pages collected 2026-12-19.
  `problem-label-func` and `problem-label-submit` give `unsupported{kind}`.
  Ordinary pages are batch. Do not infer or download a checker.
- **Samples:** pair `pre.sampledata#sample-input-<k>` with
  `pre.sampledata#sample-output-<k>`, sorted by numeric k starting at 1.
  Each existing side uses the exact §7 canonical HTML bytes. Missing partners,
  gaps, duplicate/malformed ordinals or more than 64 pairs give
  `parser_failure{pairing}`; no sample elements warns `no_samples`.
  Interactive samples are skipped before pairing validation.
- **Fixtures:** synthetic `tests/fixtures/sites/boj/`, rebuilt with
  `scripts/boj_fixtures.py`. CR-bearing bodies use `.gitattributes -text`;
  every pair within a case is distinct. Shared replay, TLS and transaction
  tests exercise the production dispatcher and offline cache.

### 8.23 SPOJ

- **Access and identity:** token `spoj`, host `www.spoj.com`, normalizing bare
  `spoj.com`. Courtesy 2 s, concurrency 1; login prefix `/login`. Accept only
  `/problems/<CODE>/` with optional trailing slash and `[A-Z0-9_]{1,8}` exactly
  as written. Shared scheme/query/fragment normalization applies; lowercase
  codes are unsupported. Every other path, including status, ranks, submit,
  contests and category lists, is `unsupported{url}` with zero requests.
  Identity `spoj:<CODE>`, key `spoj-<CODE>`, site path `problems/spoj/<CODE>`
  (flat `problems/spoj-<CODE>`). Canonical URL
  `https://www.spoj.com/problems/<CODE>/`; submit prints
  `https://www.spoj.com/submit/<CODE>/`. No bulk selection.
- **Page and limits:** one GET, requiring exactly one `#problem-name`,
  `table#problem-meta` and `#problem-body`. The collapsed name text must be
  `<CODE> - <Name>` with the requested code; mismatch is
  `unrecognized{markers}`. Title is text after the first ` - `, with the shared
  1024-byte bound. Metadata rows starting `Time limit:` give seconds × 1000;
  `1s-2s` uses the largest endpoint, all endpoints must parse to whole ms.
  `Memory limit:` gives MB × 2^20. Missing, duplicate or invalid limit rows
  leave that field unavailable with `limits_unparsed{time_ms}` or
  `limits_unparsed{memory_bytes}`. HTTP 404 is `not_found`; shared Cloudflare
  markers, status/header classification, login redirects and cooldowns apply.
- **Kind and hints:** batch by default. `Resource:` rows and breadcrumbs are
  informational. Body text containing `interactive problem` (case-insensitive)
  means interactive, with empty samples and `interactive_samples_skipped`.
  Shared English tolerance and multiple-answer hints warn without changing judging.
- **Samples:** scan direct element children of `#problem-body` in order.
  After the first child whose collapsed text is `Example`, `Example Input`,
  `Sample` or `Sample Input` (case-insensitive), collect following direct
  `pre` children. Decode text by §7, including LF for `br`.
  For one block, exactly one input label followed by exactly one output label
  delimits the two sections. A label line's collapsed text ends in `:` and
  contains `input` or `output`, case-insensitively; discard label lines,
  including labels wrapped in `b`. For two or more blocks, pair input then
  answer in order; discard an optional leading label line matching its side.
  Label-like lines later in a paired block remain sample data.
  Remove leading/trailing blank lines from each section, join lines with LF
  and apply §7's final-LF rule, preserving inner whitespace. Missing heading,
  odd/zero block count, absent/duplicate/ambiguous or out-of-order labels
  retain the problem with empty samples and warnings `no_samples`,
  `samples_unparsed`. More than 64 valid pairs is
  `parser_failure{too_many_samples}` (§7).
- **Evidence and fixtures:** real pages could not be collected: this VM
  received HTTP 403, title `Just a moment...`, at `/problems/TEST/`.
  robots.txt allows `/problems/` and disallows `/status*`, `/*/status/`,
  `/*/ranks/`. Synthetic fixtures are written from scratch from the markup
  shapes in [Competitive Companion's SPOJ parser](https://github.com/jmerle/competitive-companion/blob/master/src/parsers/problem/SPOJProblemParser.ts),
  not captured site pages. Real cases remain pending. Rebuild
  `tests/fixtures/sites/spoj/` with `scripts/spoj_fixtures.py`; CR-bearing
  bodies use `.gitattributes -text`, with distinct sample pairs per case.

### 8.24 Eolymp

- **Access and identity:** token `eolymp`, host `eolymp.com`; normalize
  `www.eolymp.com` and `basecamp.eolymp.com` before requesting. Samples use
  `eolympusercontent.com`, with a separate permit/courtesy entry. Both hosts
  use 2 s courtesy and concurrency 1. Login prefix `/signin`; shared
  Cloudflare challenge table. Only `/problems/<n>` and `/<ll>/problems/<n>`
  are supported, with optional trailing slash; `<ll>` is two lowercase ASCII
  letters. `<n>` matches `[1-9][0-9]{0,6}`, 1–9999999. Ignore query/fragment.
  Identity `eolymp:<n>`, key `eolymp-<n>`, site location
  `problems/eolymp/<n>` (flat `problems/eolymp-<n>`). Canonical request and
  submit URL: `https://eolymp.com/problems/<n>`. Other URLs are unsupported
  with zero requests, including robots-disallowed `/compete/...`, `/signin`,
  `/problems` lists and `/users`. No contests or bulk selection.
- **Flight metadata:** GET the canonical URL directly. HTTP 404 is
  `not_found`, including bodies containing `NEXT_HTTP_ERROR_FALLBACK;404`.
  In document order decode JSON arguments to `self.__next_f.push(...)`
  in script elements. Concatenate element 1 strings from arrays whose
  element 0 is 1; ignore other chunk types. Refuse concatenated Flight text
  over 8 MiB with `parser_failure{metadata}`. Locate balanced JSON objects
  using string-aware scanning and parse values with serde_json. Require
  exactly one problem object containing number, string title and string type,
  one node with type `problem-constraints`, and one with type
  `problem-examples`; missing or duplicate nodes are `unrecognized{markers}`.
  The number must equal the requested number or give `unrecognized{markers}`.
  PROGRAM means batch; every other type is `unsupported{kind}`. Collapse the
  title string; empty or over 1024 bytes means unavailable with
  `title_unparsed`. Read constraints attr `cpu-limit-max` in ms and
  `memory-limit-max` in bytes as positive decimal strings bounded by 2^53.
  Zero, missing, invalid or overflowing fields are unavailable with their
  corresponding `limits_unparsed` warnings. Ignore min and wall time limits.
  Rendered statement sections and Loading snippets are never sample sources.
- **Examples:** the examples node's children must be at most 20
  `problem-example-hint` objects, with attr index strings exactly 1..k in
  order, each with input-ref and output-ref. Refs must have the literal
  prefix `https://eolympusercontent.com/` and exactly a path
  `/files/<[a-z0-9]+>.txt` or `/objects/<[0-9a-f]+>`; no userinfo, port,
  query, fragment or other path is accepted. Invalid refs, gaps, missing
  partners, wrong children or excess examples give `parser_failure{pairing}`
  before requesting any sample. Zero children is valid with `no_samples`.
- **Raw requests:** for each example in order, GET input-ref then output-ref.
  Require 200; a non-200 sample or sample redirect gives
  `parser_failure{pairing}`. Apply the shared 8 MiB wire and decoded caps
  per asset. As with Library Checker raw files, preserve all bytes, including
  CR/CRLF, empty sides, trailing spaces and absent/extra final LF. Keep pair
  order and never deduplicate. A successful k-example fetch uses `1 + 2k`
  requests; all use the shared dispatcher budget and offline cache. A failed
  sample prevents publication. Page response supplies provenance.
- **Hints and fixtures:** no checker or interactive information is known;
  batch PROGRAM has no multiple-answer/tolerance hint. The synthetic corpus
  `tests/fixtures/sites/eolymp/` and generator `scripts/eolymp_fixtures.py`
  are written from scratch with invented values. `.gitattributes -text`
  protects raw CR-bearing bodies. Real-page fixtures remain pending.

### 8.25 oj.uz

- **Identity/access:** token `ojuz`, wire host `oj.uz`; normalize `www.oj.uz`.
  Attachments use `static.oj.uz` with their own permit/cooldown. Both use
  2 s courtesy, concurrency 1. There is no robots.txt: that path returns the
  site's 404 HTML with HTTP 200; do not request it. Login prefix `/login`,
  shared Cloudflare challenge table. Only `/problem/view/<ID>` is supported;
  ignore query (including locale) and fragment. IDs are case-sensitive
  `[A-Za-z0-9_]{1,64}`. Identity `ojuz:<ID>`, key `ojuz-<ID>`, site path
  `problems/ojuz/<ID>`, flat `problems/ojuz-<ID>`. Preserve spelling and the
  existing case-folded key collision rule. Derived keys can reach 69 bytes
  (storage §2.1). GET exactly `https://oj.uz/problem/view/<ID>`; submit URL
  `https://oj.uz/problem/submit/<ID>`. All other paths, including problem
  lists/sources, submit/statistics, submissions and contests, are unsupported
  with zero requests. No contest identity or bulk selection.
- **Recognition:** after shared challenge detection require exactly one
  `div.page-header.problem-title` containing exactly one `h1`, one limits
  table whose first two thead cells are `Time limit`, `Memory limit`, and
  one `div#statement`. Missing or duplicates give `unrecognized{markers}`.
  HTTP 404 gives `not_found`. HTTP 200 with exactly one `div.error-page`
  containing one `h1` with collapsed text `404`, and no problem-title
  header, also gives `not_found`.
- **Metadata:** collapse the h1 text excluding its `small` subtree. Empty or
  over 1024 bytes is unavailable with `title_unparsed`. Read the one
  `span.label` within h1's `small`: `Batch` means `batch`, `Output only`
  means `output_only`; Interactive, Communication, unknown, duplicate or
  missing labels give `unsupported{kind}` (the QOJ refusal outcome).
  In the limits table's first tbody row accept positive integer `ms`,
  decimal `sec`/`s` scaled exactly to ms, and integer `MiB`/`MB` or
  `KiB`/`KB` scaled by 2^20 or 2^10. Require exact two-token values;
  malformed, zero, fractional-ms or overflowing values are unavailable with
  `limits_unparsed{time_ms}` or `limits_unparsed{memory_bytes}`.
  Ignore compilation command modals and statement contents, whether PDF
  viewers or markdown/viewpdf notes. PDFs are never downloaded or parsed.
- **Attachment selection/transport:** find `div.panel` with collapsed heading
  `Attachments` (ignore icon subtrees); scan its table tbody anchors with
  href in document order. Select at most the first whose download attribute
  (or link text when absent) ends in `.zip`, ignoring ASCII case. Other
  attachments are never requested. Require the literal HTTPS URL shape
  `https://static.oj.uz/problem/<hex>/attachment/<hex>/<name>`, with nonempty
  hex components/name and no userinfo, port, query or fragment. Encoded
  characters in the URL filename are allowed; names are never local paths.
  Invalid candidates give `parser_failure{attachment}` before request 2.
  GET with no redirects, require 200, shared 8 MiB wire/decoded caps.
  Transport/status/cap or corrupt/unsupported archive failures keep page
  metadata but no archive or samples, warning `attachment_unavailable`.
  Cancellation retains its invocation failure; an absent offline archive is
  also `attachment_unavailable`. A missing cached page is `offline_miss`.
  A successful archive is saved **unchanged** as `attachments.zip`, under
  storage §5.8.14's ownership, no-clobber, kept-edited and recovery rules.
  Print `attachments.zip saved; cpf does not build graders.` No `[check]`,
  build or grader configuration is created. The page supplies provenance.
- **Samples:** use the shared bounded ZIP reader: ZIP64/encryption/unsupported
  compression, invalid central/local metadata, overlapping records and CRC
  failures are refused; names are never filesystem paths. If any entry's
  basename starts `grader.`, ends `.h`, or starts `stub.`/`manager.`, warn
  `grader_task`, save the archive, and return no samples. Otherwise pair each
  `<stem>.in` with exactly one same-directory `<stem>.out` or `<stem>.ans`.
  Ignore unpaired entries; duplicate selected names or ambiguous partners refuse
  the package. Order full stems naturally (numeric runs compare as integers,
  spelling breaks ties; `2` before `10`). At most 64 pairs, each inflated
  side at most 8 MiB and aggregate 64 MiB, as QOJ. Normalize plain UTF-8
  sample files through the shared CR/CRLF, NBSP and final-LF rules, preserving
  empty sides. With no attachment or no pairs, record without samples.
  Every successful empty result also warns `no_samples`. A problem costs
  exactly one request without a ZIP, or two with one, absent shared retries
  or page redirects. The same logical responses work offline.
- **Fixtures:** invented skeletons and archives under `tests/fixtures/sites/ojuz/`,
  reproducible using `scripts/ojuz_fixtures.py`; protected with `-text`.
  Real-page excerpts remain pending.

### 8.26 Recognised sites without a parser

A recognised site has URL recognition and an identity grammar, but no parser.
`resolve` returns an ordinary `ProblemRef` for the problem forms below.
`fetch_problem` immediately returns `unsupported{no_parser}`, before any request,
permit, cache lookup or budget use. Offline has the same result, never
`offline_miss`. Human failure output and the terminal prompt render
`unsupported: no_parser (cpf cannot read <site> pages yet)`; the machine reason
remains `no_parser`. There are no submit URLs for these sites or Codeforces EDU.

A failed first fetch is eligible for the existing placeholder machinery
(storage §5.8.15): `--create-on-failure` or approved terminal prompt creates
only the ordinary placeholder, records the canonical URL and exits 9. Without
approval there is no problem directory, the hint line is printed and exit is 12.
A later `cpf fetch .` fails the same way with exit 12 and preserves the existing
problem's bytes: it is not eligible for another placeholder (P3).

Contest, round and list forms in the table are refused by `resolve` as
`unsupported{contest_no_parser}`: zero requests, no writes and no prompt, even
with `--create-on-failure` (user decision 2026-12-20). Other paths on a recognised
host give `unsupported{url}`. A grammatically valid identity whose derived key
`<site>-<native>` exceeds 64 bytes gives `unsupported{identity_too_long}` at
resolution. Composite natives join parts with `.`; parts may contain `-`.
Natives never contain `..`, start with `.` or end with `.`.

Hosts match exactly after URL lower-case normalization; both HTTP and HTTPS
are accepted. Ignore one trailing `/`, fragments and queries, except named
parameters of query-based forms. Read those parameters in any order, ignore
unrelated parameters and refuse repeated identity parameters as `unsupported{url}`.
The canonical URL is stored in `problem.toml`.

| Site | Hosts | Problem forms → native | Canonical URL | Native grammar | Contest forms → `contest_no_parser` |
|---|---|---|---|---|---|
| `hackerrank` (contest challenges only; practice in §8.48) | `www.hackerrank.com`, `hackerrank.com` | `/contests/<c>/challenges/<slug>[/problem]` → `<c>.<slug>` for c other than `master` | `https://www.hackerrank.com/contests/<c>/challenges/<slug>/problem` | two `[a-z0-9][a-z0-9-]{0,52}` parts | `/contests/<c>`, `/contests/<c>/challenges` |
| `hackerearth` (challenge only; practice in §8.44) | `www.hackerearth.com`, `hackerearth.com` | `/challenges/<type>/<contest>/<k>/<slug>/` → `<contest>.<slug>`; k is `algorithm` or `approximate` | `https://www.hackerearth.com/challenges/<type>/<contest>/<k>/<slug>/` | two `[a-z0-9][a-z0-9-]{0,51}` parts | `/challenges/<type>/<contest>/`, `/challenge/<…>/problems/` |
| `csacademy` | `csacademy.com` | `/contest/<c>/task/<t>[/statement\|/solution\|/discussion\|/statistics\|/submissions]` → `<c>.<t>` (`archive` is ordinary) | `https://csacademy.com/contest/<c>/task/<t>/` | two `[A-Za-z0-9][A-Za-z0-9_-]{0,40}` parts | `/contest/<c>/` |
| `hackercup` | `www.facebook.com`, `facebook.com` | `/codingcompetitions/hacker-cup/<year>/<round>/problems/<letter>` → `<year>.<round>.<letter lower-case>` | `https://www.facebook.com/codingcompetitions/hacker-cup/<year>/<round>/problems/<LETTER>` (letter spelling as supplied) | `20[0-9]{2}\.[a-z0-9][a-z0-9-]{0,30}\.[a-z][a-z0-9]{0,3}` | `/codingcompetitions/hacker-cup/<year>/<round>`, `/codingcompetitions/hacker-cup/<year>`, `/codingcompetitions/hacker-cup` |
| `codejam`, `kickstart` | `codingcompetitions.withgoogle.com` | `/<kind>/round/<r>/<p>` → site `<kind>`, lower-case `<r>.<p>` | `https://codingcompetitions.withgoogle.com/<kind>/round/<r>/<p>` | `[0-9a-f]{16}\.[0-9a-f]{16}` | `/<kind>/round/<r>`, `/<kind>/archive`, `/<kind>` |
| `hdu` | `acm.hdu.edu.cn` | `/showproblem.php?pid=<n>` → `<n>` | `https://acm.hdu.edu.cn/showproblem.php?pid=<n>` | `[1-9][0-9]{3,5}` | `/contests/contest_showproblem.php?…`, `/contest/problem?…`, `/contests/contest_show.php?…`, `/contest/problems?…` (contest-local pid) |
| `vnoj` | `oj.vnoi.info` | `/problem/<code>` → `<code>` | `https://oj.vnoi.info/problem/<code>` | `[a-z0-9_]{1,32}` | `/contest/<key>`, `/contest/<key>/…` |
| `lightoj` | `lightoj.com` | `/problem/<slug>` → `<slug>` | `https://lightoj.com/problem/<slug>` | `[a-z0-9][a-z0-9-]{0,55}` | `/contest/<c>`, `/contest/<c>/…`; contest slugs are not verified practice slugs |
| `uva` | `onlinejudge.org`, `uva.onlinejudge.org` | `/index.php?…page=show_problem&problem=<n>` → internal `<n>` (`option`, `Itemid` ignored) | `https://onlinejudge.org/index.php?option=com_onlinejudge&Itemid=8&page=show_problem&problem=<n>` | `[1-9][0-9]{0,5}` | `/index.php?…page=show_contest…` |
| `livearchive` | `icpcarchive.ecs.baylor.edu`, `livearchive.onlinejudge.org` | same query form as UVa → internal `<n>` | `https://icpcarchive.ecs.baylor.edu/index.php?option=com_onlinejudge&Itemid=8&page=show_problem&problem=<n>` | `[1-9][0-9]{0,5}` | as UVa |

UVa and Live Archive PDF paths `/external/<v>/<n>.pdf` give `unsupported{url}`:
they carry public problem numbers, a different identity space.

**Extensions of existing sites.** Codeforces EDU accepts exactly
`codeforces.com/edu/course/<course>/lesson/<lesson>/<step>/practice/contest/<cid>/problem/<X>`.
The three course/lesson/step fields match `[1-9][0-9]{0,5}`; cid matches
`[1-9][0-9]{5,6}` and labels follow §8.7 unchanged. Identity is
`codeforces:edu<cid>-<x lower-case>`, for example `codeforces:edu279653-a`.
Canonical URL is the supplied EDU path normalized to `https://codeforces.com`
with query/fragment/trailing slash removed. Fetch gives `no_parser` before
requests. The same path ending at `/practice/contest/<cid>` is a practice list
and gives `contest_no_parser`; shorter EDU paths give `unsupported{url}`.
The problem identity grammar admits an `edu[1-9][0-9]{5,6}` contest part, but
`codeforces_contest_native` and existing `/contest/…` forms never accept it.
There are no EDU contest identities or submit URLs.

Kattis additionally accepts `/contests/<c>/problems/<id>` on `open.kattis.com`
and `/problems/<id>` or `/contests/<c>/problems/<id>` on one-label
`<instance>.kattis.com` (`[a-z0-9][a-z0-9-]{0,62}`). These give the ordinary
`kattis:<id>` and canonical `https://open.kattis.com/problems/<id>`; the parser
and grammar are unchanged. A task not public on open fails `not_found` and
is placeholder-eligible. `/contests/<c>` and `/contests/<c>/problems` on any
accepted host give `contest_no_parser`, with zero requests.

### 8.27 TIOJ

- **Identity/access**: preserve the existing `tioj:<n>` identity, grammar
  `[1-9][0-9]{0,5}`, and `/problems/<n>` forms on `tioj.ck.tp.edu.tw`.
  Normalize HTTP, a trailing slash, query and fragment as before. Canonical
  URL and the one logical GET are `https://tioj.ck.tp.edu.tw/problems/<n>`.
  `/contests/<n>` and descendants still fail `contest_no_parser` at resolution.
  Login prefix `/users/sign_in`; HTTP 404 is `not_found`. Shared Cloudflare
  challenge table, §3.2 redirects, 2 s courtesy and concurrency 1 apply.
- **Required HTML markers**: exactly one `h4.page-header` whose collapsed
  text is `<n> . <title>` with the requested number; exactly one table whose
  `thead` has these five collapsed `th` texts in order: `No.`,
  `Time Limit (ms)`, `Memory Limit (VSS, KiB)`, `Output Limit (KiB)`,
  `Subtasks`. Ignore `a` help-link text in headers. A missing, duplicate or
  mismatched marker is `unrecognized{markers}`. Collapse title whitespace;
  empty or over 1024 UTF-8 bytes gives unavailable title and `title_unparsed`.
- **Limits**: over `tbody` rows, maximum positive decimal integer in time
  column (ms) and maximum positive decimal integer in memory column × 1024
  bytes. Zero rows, missing/invalid/zero/overflow cells make only that field
  unavailable with `limits_unparsed{time_ms}` or `{memory_bytes}`.
- **Samples**: `h1.panel-title` text `Sample Input <k>` / `Sample Output <k>`
  must precede exactly one `pre.sample-testdata` inside its enclosing panel.
  Each side must have exactly the serials 1..m in order, once each, and the
  same serial set; otherwise `parser_failure{pairing}`. Other panel headings
  (description, formats, hints, tags, statistics) are ignored. Decode HTML
  references and use §7 sample normalization, including CRLF/CR → LF and
  final LF when needed. Literal prose such as `//No Input` is a sample.
  Zero panels yields `no_samples`; 65 or more pairs gives
  `parser_failure{too_many_samples}`. Kind is batch, no checker or
  interactive hints are read. Submit URL:
  `https://tioj.ck.tp.edu.tw/problems/<n>/submissions/new`.

### 8.28 CodeChef

- **Identity/access**: `codechef:<CODE>`, `[A-Z0-9_]{1,30}`, unchanged.
  Accept `codechef.com` and `www.codechef.com`, `/problems/<CODE>` and
  `/<seg>/problems/<CODE>` (contest/language segment ignored), upper-case
  code, normalize HTTP/trailing slash/query/fragment as before. Canonical
  URL remains `https://www.codechef.com/problems/<CODE>`. The only initial
  request is GET `https://www.codechef.com/api/contests/PRACTICE/problems/<CODE>`;
  HTML statement pages are robots-excluded and are never requested.
  `/<CONTEST>` and `/<CONTEST>/problems` still fail `contest_no_parser`, with
  the existing `[A-Z0-9_]{2,30}` grammar containing a digit. Login `/login`,
  shared Cloudflare table, §3.2 redirect safety, 2 s courtesy/concurrency 1.
- **Recognition**: HTTP 404 or a 200 JSON object with `status: "error"`
  is `not_found`. Otherwise require an object with `status: "success"`,
  string `problem_code` equal to the request and string `problem_name`.
  Missing/wrong marker types or identity mismatch is `unrecognized{markers}`.
  Non-UTF-8, invalid JSON or a JSON body over 8 MiB also gives that failure
  (including transport cap refusals). Cloudflare classification precedes JSON.
- **Metadata**: collapsed `problem_name` is title; empty or over 1024 bytes
  gives `title_unparsed`. `max_timelimit` is a positive decimal string in
  seconds, rounded to nearest ms (half up). Missing, zero, invalid or overflow
  gives unavailable time and `limits_unparsed{time_ms}`. Memory is unpublished
  and unavailable without warning. Kind is batch; no checker/interactive
  information or statement markdown (`body`) is read.
- **Samples**: `problemComponents.sampleTestCases` array, in order, with
  string `input`/`output`; skip entries with `isDeleted: true` before checking
  their sample fields. Missing components/array or non-string sample fields
  discard all samples, keep the problem and warn `samples_unparsed` plus
  `no_samples`. Empty array gives `no_samples`. Use shared JSON sample
  normalization (§7 CRLF/CR, NBSP and final LF; empty remains empty).
  At most 64 active pairs, else `parser_failure{too_many_samples}`.
  Submit URL `https://www.codechef.com/submit/<CODE>`.

### 8.29 ZeroJudge

- **Identity/access**: unchanged `zerojudge:<id>`, `[a-z][0-9]{3,4}`, lower-case
  id, exact host `zerojudge.tw`, `/ShowProblem?problemid=<id>`; resolve the
  raw query, refuse duplicate identity parameters, ignore unrelated parameters,
  normalize HTTP/trailing slash/fragment as before. Canonical URL remains
  `https://zerojudge.tw/ShowProblem?problemid=<id>`. One logical GET uses
  `https://zerojudge.tw/ShowProblem.api?problemid=<id>`; canonical page has no
  statement. `/ShowContest` and `/ShowProblem` with `contestid` still fail
  `contest_no_parser`. Login `/Login`, HTTP 404 `not_found`, shared Cloudflare
  table, §3.2 redirects, 2 s courtesy/concurrency 1.
- **Recognition**: JSON object with `success: true`, object `data.result`,
  string `problemid` equal to the request, string `title`, string `judgemode`,
  numeric `memorylimit`, array `testdataPairs`, arrays of strings
  `sampleinputs`/`sampleoutputs`. Missing/wrong types, mismatched identity or
  success other than true → `unrecognized{markers}`. A body over 8 MiB,
  invalid JSON or non-UTF-8 has the same failure, including transport cap
  refusals. Challenge classification precedes JSON recognition.
- **Metadata**: collapsed title, empty/over 1024 bytes → `title_unparsed`.
  `Tolerant`/`Strict` are batch, all other modes → `unsupported{kind}`.
  Memory is positive numeric MB × 1048576 bytes. Time is the maximum positive
  numeric `timelimit` in `testdataPairs`, seconds × 1000 rounded to nearest
  ms. Empty testdata or any invalid/nonpositive limit makes that field
  unavailable with its `limits_unparsed` warning; the other field survives.
  No checker/interactive information is read.
- **Samples**: zip `sampleinputs[i]` and `sampleoutputs[i]`; unequal lengths
  → `parser_failure{pairing}`. Both empty → `no_samples`; over 64 pairs →
  `parser_failure{too_many_samples}`. Normalize with shared JSON sample rules
  (CRLF/CR → LF, NBSP → space, final LF when needed; empty remains empty).
  Submit URL `https://zerojudge.tw/Submit?problemid=<id>`.

### 8.30 acmp (C35)

- **Access and identity:** token `acmp`, hosts `acmp.ru` and `www.acmp.ru`.
  Keep the existing identity grammar `[1-9][0-9]{0,4}`, key `acmp-<n>` and
  site path `problems/acmp/<n>` (flat `problems/acmp-<n>`). Both
  `/index.asp?main=task&id_task=<n>` and `/?main=task&id_task=<n>` require
  `main=task` and `id_task`; raw-query handling and canonicalization stay
  as in §8.26 (other parameters ignored, repeated identity parameters refused,
  `id_problem` unsupported). Canonical URL and single GET:
  `https://acmp.ru/index.asp?main=task&id_task=<n>`. No redirect is needed;
  shared §3.2 redirect policy applies. Courtesy 2 s, concurrency 1, default
  `/login` path, shared challenge table. No contest parser. Submit URL:
  `https://acmp.ru/index.asp?main=send&id_task=<n>`.
- **Charset:** only this adapter opts into `WINDOWS_1251` under §7 step 1.
  A typical response has `Content-Type: text/html` and, within 1024 bytes,
  `<meta http-equiv="Content-Type" content="text/html; charset=windows-1251">`.
  Explicit UTF-8 and BOM pages remain accepted; `koi8-r` is unsupported.
- **Recognition:** classify shared challenges first. HTTP 404 is `not_found`;
  HTTP 200 with no `h1` and text `Задача №<n> не найдена!` in
  `center > font[color=red] > b` is also `not_found`. Otherwise require
  exactly one `td` with collapsed text `ЗАДАЧА №<n>` equal to the request
  (a different number or duplicate fails), and exactly one `h1` element;
  missing/wrong markers give `unrecognized{markers}`. CSS `h1 {…}` inside
  `style` is text and cannot match. Collapse whitespace including NBSP.
- **Metadata:** collapsed `h1` title; empty or over 1024 UTF-8 bytes warns
  `title_unparsed`. Limits come from the first `center > i` after `h1`,
  e.g. `(Время: 1.5 сек. Память: 32 Мб Сложность: 17%)`. Time is a
  positive decimal with `.` or `,`, followed by `сек.`, scaled exactly to
  milliseconds and rounded half up. Memory is a positive integer followed
  by `Мб`, multiplied by 1048576. Missing/zero/invalid fields independently
  warn `limits_unparsed{time_ms}` or `limits_unparsed{memory_bytes}`;
  `Сложность` is ignored. Kind is batch: although examples are labelled
  INPUT.TXT/OUTPUT.TXT, the site's convention also accepts standard streams;
  cpf does not verify that convention. No checker or interactive information
  is read.
- **Samples:** require at most one `table.main`; more gives
  `parser_failure{pairing}`. The first row must have exactly three `th`
  with collapsed text `№`, `INPUT.TXT`, `OUTPUT.TXT`. Subsequent rows must
  have exactly three `td`: decimal k = 1, 2, … in order, input, output.
  Wrong headers/cell counts/indices or more than 64 pairs give
  `parser_failure{pairing}`. HTML5-inserted row groups are accepted. No table
  gives zero samples and `no_samples`. Samples use §7 steps 3–5: each `br`
  becomes LF, NBSP becomes space, and nonempty sides gain a final LF when
  needed; stored bytes are UTF-8.
- **Fixtures:** all invented, under `tests/fixtures/sites/acmp/`, generated
  from scratch by `scripts/acmp_fixtures.py` with `str.encode("cp1251")`.
  Legacy/CR-bearing bodies are protected as binary with `.gitattributes`.
  Real-page excerpts remain pending.

### 8.31 Saved pages (`--from-html`)

`cpf fetch <problem-url-or-ref> --from-html <path>` parses a page saved by
its user in a browser: **Save as… → Web page, HTML only**. Use `-` for stdin.
This is the manual path for sites that refuse automated requests, including
SPOJ, DMOJ and Project Euler. cpf never bypasses a challenge; a saved challenge
or login page still fails with the adapter's usual class.

- **Target:** exactly one recognised problem URL, or an existing problem
  reference / `.` whose recorded identity and URL agree. Contest, section,
  bulk (`--only`, `--all-in-section`), several targets and unknown-site URLs
  are usage errors (exit 2) naming `--from-html`. A recognised problem without
  a parser (§8.26, including Codeforces EDU) remains `unsupported{no_parser}`.
- **Support:** only adapters whose problem fetch uses exactly one logical
  request returning the HTML task page. Capability is decided before opening
  the input or writing anything. All other parsers give `unsupported{from_html}`
  (exit 12), even when the particular problem would need no second request.
  This table derives from §8.1 and the adapters' request paths:

  | Adapter | Problem requests | Saved page |
  |---|---|---|
  | AtCoder | one HTML page | supported |
  | CSES | one HTML page | supported |
  | Codeforces (public / gym) | one HTML page | supported |
  | Kattis | one HTML page | supported |
  | yukicoder | one HTML page | supported |
  | DMOJ | one HTML page | supported |
  | laptrinhonline | one HTML page | supported |
  | MCPT | one UTF-8 HTML page | supported |
  | HUSC | one HTML page (text statements) | supported |
  | Timus | one HTML page | supported |
  | POJ | one HTML page, plain HTTP | supported |
  | HackerRank practice | one UTF-8 HTML page with percent-encoded JSON | supported |
  | HackerEarth practice | one logical HTML GET (legacy redirect) | supported |
  | Algotester | one UTF-8 HTML page | supported |
  | infoarena | one HTML page | supported |
  | KOI Study | one HTML page with embedded JSON | supported |
  | Dotcpp | one HTML page | supported |
  | EOJ (`ecnu`) | one HTML page | supported |
  | Acepta el Reto | one HTML page | supported |
  | acmp | one HTML page, Windows-1251 approved | supported |
  | Project Euler | one HTML page | supported |
  | USACO | one HTML page | supported |
  | Luogu | one HTML page with embedded JSON | supported |
  | Quera | one HTML page with embedded Markdown JSON | supported |
  | Baekjoon | one HTML page | supported |
  | SPOJ | one HTML page | supported |
  | TIOJ | one HTML page | supported |
  | NTUCPC | one HTML page | supported |
  | NTHU OJ | one HTML page | supported |
  | NZOI Training | one HTML page | supported |
  | Toph | one UTF-8 HTML page | supported |
  | MatCom Online Grader | one UTF-8 HTML page | supported |
  | Library Checker | metadata and assets | unsupported |
  | AOJ | description and samples API | unsupported |
  | QOJ | page and optional archive | unsupported |
  | Universal Cup | page and optional archive | unsupported |
  | UOJ | page and optional archive | unsupported |
  | Szkopuł | Polish page and optional English page | unsupported |
  | LibreOJ | JSON POST API | unsupported |
  | oj.uz | page and optional attachment ZIP | unsupported |
  | Eolymp | HTML / Flight metadata and raw sample assets | unsupported |
  | CodeChef | JSON API | unsupported |
  | ZeroJudge | JSON API | unsupported |
  | Informatics | JSON API; Moodle shell has no statement | unsupported |

- **No HTTP state:** a transport supplies the one logical response directly
  from file bytes, before the dispatcher. No permit or cooldown is read or
  written; no wire request, HTTP cache access, or budget use occurs. This is
  identical with or without `--offline` / `http.offline`. Even `challenge` and
  `auth_required` persist no cooldown. Existing HTTP state is untouched.
- **Input:** a regular file or stdin. Missing, unreadable or non-regular input
  is a usage error (2) before any workspace write. Read at most the adapter's
  decoded body cap (§3.3), plus one byte to detect overflow. Over the cap is
  `network{too_large_decoded}` (12), never a truncated parse. All supported
  adapters currently have an 8 MiB cap. No decompression is applied.
- **Charset:** there is no Content-Type header. Use precisely §7's no-header
  decoding: UTF-8 BOM, otherwise the first complete charset meta declaration
  within 1024 raw bytes (HTML sniffing), otherwise UTF-8. acmp still accepts
  Windows-1251; UTF-8-only adapters retain their existing validation precedence
  and `unsupported{charset}` refusal for unapproved declarations.
- **Identity:** there is no actual final URL. The transport supplies the
  target's canonical URL to the adapter's ordinary final-URL check. After
  recognition, inspect the first `<link rel="canonical" href>`; only if none
  exists, use the first `<meta property="og:url" content>`. An absolute http(s)
  URL must resolve through the same adapter to the requested problem identity;
  another identity or an unresolvable URL gives `unrecognized{redirect}`.
  A canonical or Open Graph URL with an empty written host (for example MCPT's
  `https:///problem/<code>`) is treated as absent before URL parsing; a valid
  Open Graph URL is still checked when the canonical link has an empty host.
  Relative or non-http(s) values do not supply an identity. With neither,
  the target identity stands. Canonical takes precedence over Open Graph.
- **Parsing:** identical recognition marker tables, samples, pairing, limits,
  warnings and `no_samples`. Browser-saved DOM may differ after scripts run.
  If saving changes markup required by an adapter, it fails as `unrecognized`;
  cpf adds no browser-specific parser cases. Prefer HTML only, not a complete
  page directory or an MHTML archive.
- **Publication:** ordinary creation or refetch, including filling a placeholder
  from storage §5.8.15; user tests and edited samples keep the usual
  rules. Failures are ordinary site failures (12) and do not change an existing
  problem's content. No placeholder is offered or created in this mode;
  combining `--create-on-failure` with `--from-html` is a usage error (2).
- **Provenance:** `url` and `final_url` are the canonical problem URL,
  `fetched_at` is the input-read time, `body_sha256` hashes exactly the input
  bytes, `from_cache = false`, `source = "file"`, and `status` is absent.
  Online/cache provenance consistently omits `source` and retains HTTP status
  and `from_cache`. Never record the local path. Storage §5.8.10 and report
  §6.1 specify the versioned durable and report shapes. Human output says
  "parsed from saved page"; the report carries file provenance.
- **UI:** this option belongs to the CLI; the terminal fetch form is unchanged.

### 8.32 POJ (plain HTTP)

- **Transport and identity:** token `poj`, exact input hosts `poj.org` and
  `www.poj.org`. Both input schemes resolve to canonical
  `http://poj.org/problem?id=<n>`; `www` is never requested. Native
  `[1-9][0-9]{3,4}`, identity `poj:<n>`, key `poj-<n>`, site path
  `problems/poj/<n>` (flat `problems/poj-<n>`). Request scheme is explicitly
  `http`. POJ answers on port 80; HTTPS times out (user decision 2026-12-25).
  Pages travel unencrypted and can be read or altered in transit; they are
  untrusted input like all responses and no scraped value becomes a judging
  setting (§1), so the exposure is the page content itself. No TLS handshake
  for the canonical request, no TLS failure reported for that HTTP connection.
  `cpf doctor` inspects local capabilities; it makes no site handshake probes.
- **Resolution:** exact path `/problem`, exactly one `id` parameter in any
  order; ignore unrelated parameters and fragments. Missing/repeated/invalid
  `id` → `unsupported{url}`. Any `cid` parameter, or `/showcontest`, gives
  `unsupported{contest_no_parser}`. Other paths (including `/problem/`) give
  `unsupported{url}`. No bulk or contests. Courtesy spacing 2 s, concurrency 1.
  Keep the query when checking redirect identity. Login path prefixes `/login`
  and `/loginlog` → `auth_required` before following. Shared challenge table;
  no Cloudflare observed. Submit displays only
  `http://poj.org/submit?problem_id=<n>`, never requests it.
- **Recognition and title:** exactly one `div.ptt` and one `div.plm`.
  HTML tag case and unquoted attributes use the shared HTML5 parser; class
  tokens match exactly. Collapse `div.ptt` text; ignore `<title>` (`<n> --
  <title>`). Empty/overlong title gives `title_unparsed`. A 200 page without
  the required markers is `unrecognized{markers}`. Collapsed body containing
  `Can not find problem` gives `not_found`; this marker is **unverified**,
  since no real unknown-problem response is known. Shared challenge wins first.
- **Limits:** collapsed `td` texts inside `div.plm`: `Time Limit: <int>MS`,
  optional `Case Time Limit: <int>MS`, and `Memory Limit: <int>K`. `MS` is
  case-insensitive; integers must be positive and fit the published field.
  K = 1024 bytes. Use Case Time Limit when present (per test), otherwise Time
  Limit. Missing, duplicate, malformed or overflowing selected values give
  `limits_unparsed{time_ms}` / `limits_unparsed{memory_bytes}` independently.
  A malformed Case Time Limit never falls back to Time Limit. Other cells
  (submission/accepted counts) are ignored. Exact cell text `Special Judge`
  gives `multiple_answers_hint` (as yukicoder SI-13.02). Kind is always batch.
- **Sections and samples:** walk `p.pst` headings in document order. Prose
  follows in `div.ptx`; `Description`, `Input`, `Output`, optional `Hint` and
  `Source` are recognised. Run the shared English tolerance/multiple-answer
  hint tables on Description, Input, Output and Hint only. A `Sample Input`
  heading, optionally followed by a space and digits, must be followed by
  `pre.sio`; the next sample heading must be `Sample Output` (same optional
  numeric suffix grammar), with its `pre.sio`. Pair in order, without using
  the numeric suffix as identity. Use §7 bytes: decode entities, br → LF,
  preserve whitespace and append final LF when needed. No sample headings →
  `no_samples`. Unpairable headings or missing `pre.sio` → `samples_unparsed`
  and `no_samples`, retain the problem with zero samples (SPOJ §8.23 pattern).
  Shared sample size/count caps still apply. UTF-8 declaration uses §7 step 1.
- **Cache and fixtures:** cache key includes full scheme and query (`GET
  <URL>` before hashing); HTTP and HTTPS keys differ. Offline uses the stored
  POJ HTTP entry, including a stored allowed HTTPS final URL, with zero
  requests. Synthetic fixtures in `tests/fixtures/sites/poj/` are written
  from scratch by `scripts/poj_fixtures.py`; all pairs within a case differ.

### 8.33 NTUCPC

- **Identity/access:** token `ntucpc`, exact host `oj.ntucpc.org` (lower-case
  normalized). Problem and contest numbers both match `[1-9][0-9]{0,5}`.
  `/problems/<n>` and `/contests/<c>/problems/<n>` resolve to the global
  identity `ntucpc:<n>`, key `ntucpc-<n>`, canonical URL and one logical GET
  `https://oj.ntucpc.org/problems/<n>`. Contest chrome never changes problem
  identity (the §8.26 Kattis precedent). `/contests/<c>` selects a contest,
  identity `ntucpc:<c>`, key `ntucpc-<c>`, canonical URL and one enumeration
  GET `https://oj.ntucpc.org/contests/<c>`. Site layouts are
  `problems/ntucpc/<n>` and `contests/ntucpc/<c>`; flat layouts use the keys.
  Normalize HTTP to HTTPS; ignore one trailing slash, query and fragment.
  Every other path, including `/problems`, `/problems/tag/...`, problem
  submission paths, `/contests/<c>/submissions`, `/posts`, `/dashboard`,
  `/single_contest/<c>` and `/users/...`, gives `unsupported{url}` with zero
  requests. Login prefix `/users/sign_in` gives `auth_required`; HTTP 404,
  even with an HTML body, gives `not_found`. Shared Cloudflare markers and
  §3.2 redirects apply; another problem is `unrecognized{redirect}`. Courtesy
  spacing is 2 s, concurrency 1; shared dispatcher, permit, budgets, cache,
  offline, status, fsck and layout rules apply unchanged.
- **Problem parser:** use §8.27 unchanged, with the site and host supplied by
  the problem reference; do not copy the parser. The additional four-header
  table (`No.`, `Testdata Range`, `Constraints`, `Score`) is ignored. CJK titles
  and bracketed prefixes such as `[Tutorial]` are retained; LF and CRLF sample
  bodies use §7. Kind is batch; tolerance prose adds no checker or hint rules.
  Submit URL is `https://oj.ntucpc.org/problems/<n>/submissions/new`.
- **Contest parser:** title is the collapsed text of the unique
  `h4.page-header`, at most 1024 UTF-8 bytes; missing, duplicate, empty or
  overlong titles give `title_unparsed`. Require exactly one `div.panel`
  with `h1.panel-title` collapsed text exactly `Tasks`; zero or several gives
  `unrecognized{markers}`. Read anchors from its `div.panel-body` in order.
  Each href must literally be `/contests/<c>/problems/<n>` for this contest,
  with valid n; foreign/absolute links, another contest, query, fragment or
  extra path give `parser_failure{member}`. Collapsed anchor text must match
  `^p([A-Z]{1,3}) ([1-9][0-9]{0,5})\. .+$`, with number equal to the href;
  otherwise `parser_failure{label}`. Capture letters only as label (`pAA`
  becomes `AA`); member identity is `ntucpc:<n>`. Duplicate labels or identities
  give `parser_failure{duplicate}`; more than 10 000 gives
  `parser_failure{too_many}`. A Tasks panel with no anchors is a valid empty
  contest. Bulk membership, `--only`, the 50-member bound, shared budgets,
  refetch, offline and placeholder rules are §8.6, as for Universal Cup (§8.21).
- **Fixtures:** invented from this description, never copied from real pages,
  under `tests/fixtures/sites/ntucpc/`, generated by
  `scripts/ntucpc_fixtures.py`. The shared TIOJ behavior and corpus stay unchanged.

| ID | Input / condition | Required result |
|---|---|---|
| SI-37.01 | ordinary, contest-scoped and normalized problem URLs | global identity and canonical single GET; §8.27 rules unchanged |
| SI-37.02 | CJK/prefix title, CRLF samples and extra score table | preserved title, §7 sample bytes, subtask limit maxima |
| SI-37.03 | header mismatch, missing limits, HTML 404, login or another problem redirect | markers, not_found, auth_required or redirect failure; no target request |
| SI-37.04 | contest A/B/C, AA, empty/missing/duplicate Tasks, unavailable title | ordered global members; empty allowed, markers or title warning as specified |
| SI-37.05 | label/number mismatch, foreign/other-contest/query/fragment/extra-path links, duplicates, 10 001 members | exact label/member/duplicate/too_many failures |
| SI-37.06 | unsupported paths, invalid numbers | unsupported{url}, zero requests |
| SI-37.07 | --only, 51 members, invocation budget, offline, placeholders, status/fsck and layout migration | shared §8.6 semantics and durable identities |

### 8.34 laptrinhonline.club (a DMOJ instance)

Shares the DMOJ parser of §8.11 through the fork profile also used by MCPT
(§8.50); dmoj.ca and laptrinhonline behaviour and fixtures are unchanged.
Only the differences from dmoj.ca are listed.

- **Access and identity:** token `laptrinhonline`, input hosts
  `laptrinhonline.club` and `www.laptrinhonline.club` (both serve pages). The
  canonical URL and the one logical GET are always
  `https://laptrinhonline.club/problem/<code>`; `www` is never requested.
  HTTP input is normalised to HTTPS; one trailing slash, query and fragment are
  ignored. Code `[a-z0-9]{1,20}` exactly as written (digit-leading and
  all-digit codes occur). Identity `laptrinhonline:<code>`, key
  `laptrinhonline-<code>` (at most 15 + 20 bytes), site location
  `problems/laptrinhonline/<code>` (flat `problems/<key>`). Submit URL
  `https://laptrinhonline.club/problem/<code>/submit`, displayed only.
- **Resolution:** only `/problem/<code>` resolves. `/contest/<key>` and its
  descendants give `unsupported{contest_no_parser}`: contest tables have no
  labels, as on dmoj.ca. Every path that §8.11 refuses (`/problem/<code>/pdf`,
  `/submit`, `/editorial`, `/problems`, `/submissions`, `/user/...`,
  `/api/...`, other hosts, ports, invalid codes) gives `unsupported{url}` with
  zero requests.
- **Transport:** as §8.11: spacing 2 s, concurrency 1, login prefix
  `/accounts/login` gives `auth_required`, 404 gives `not_found` (a real
  unknown problem answers 404 with the heading `No such problem`), shared
  Cloudflare markers (none seen), a redirect to another problem gives
  `unrecognized{redirect}`. `robots.txt` is the standard DMOJ one and allows
  `/problem/<code>`.
- **Statement element:** user comments reuse the class (`div.content
  .content-description`), so a page can hold up to ten `div.content-description`.
  The statement is the unique `div.content-description` that is a direct child
  of `div#content-left`; none or several give `unrecognized{markers}`. Comments
  are never read, for samples or hints.
- **Title, limits, kind and hints:** unchanged from §8.11 (`div.problem-title >
  h2`, `Time limit:` / `Memory limit:` entries such as `1.0s`, `977M`,
  per-language limits ignored, English interactive phrase, English hint
  tables on the statement). Vietnamese prose is not matched. `#problem-types`
  is ignored.
- **Samples:** sample labels are free text. In this order:
  1. If any heading inside the statement matches the dmoj.ca rule (§8.11),
     use that rule unchanged (including `parser_failure{pairing}`).
  2. Otherwise find the first **marker**: an `h1`–`h6`, or a `p` whose only
     non-whitespace child is one `strong`, `em` or `b`, whose collapsed text
     with one trailing `:` removed matches case-insensitively (Unicode
     lower-case, canonical equivalence) `ví dụ`, `example`, `examples`,
     `sample` or `samples`, optionally followed by a space and digits. An image
     inside the marker is ignored. No marker gives zero samples and
     `no_samples`; a `pre` alone never makes a sample, since format sections
     before the marker are `Input`/`Output` labels followed by a `pre`.
  3. After the first marker, a **label** is an `h1`–`h6` or such a `p` whose
     collapsed text (trailing `:` removed, case-insensitive) is `input`,
     `đầu vào` or `dữ liệu vào` (input side), or `output`, `đầu ra` or
     `dữ liệu ra` (output side). Each label's next element sibling must be a
     `pre`; its bytes are the `pre` descendants' text with §7 normalisation.
     Further markers (`Ví dụ 2`) only separate pairs and change nothing else.
     Pair labels in document order, input then output.
  4. A label after the marker with no `pre` next, two inputs in a row, an
     output first or a dangling input gives `samples_unparsed` and
     `no_samples`, retaining the problem with zero samples (SPOJ §8.23
     pattern); no pair is guessed. More than 64 pairs give
     `parser_failure{too_many_samples}`.
  On the seven real pages examined this finds 1, 1, 1, 1 and 2 pairs, zero on
  a page without samples, and zero on one whose sample has no marker
  (accepted: no guessing).
- **Fixtures:** `tests/fixtures/sites/laptrinhonline/` is written from scratch
  with invented titles, statements and samples; no real page is copied and no
  case holds two identical sample pairs. Real pages are not published.

### 8.35 NZOI Training

- **Identity and access:** token `nzoi`, exact host `train.nzoi.org.nz`
  (lower-case normalized; HTTP input becomes HTTPS; one trailing slash, query
  and fragment are ignored). Problem form `/problems/<n>`, native
  `[1-9][0-9]{0,5}`, identity `nzoi:<n>`, key `nzoi-<n>`, site path
  `problems/nzoi/<n>` (flat `problems/nzoi-<n>`). Canonical URL and the one
  logical GET are `https://train.nzoi.org.nz/problems/<n>`. `/contests/<c>` and
  every descendant give `unsupported{contest_no_parser}` at resolution: the
  contest problem table has no labels (as DMOJ §8.11). `/problems/<n>/submit`,
  `/problems/<n>/files`, `/problems`, `/accounts/...`, `/upcoming`, `/past`
  and every other path give `unsupported{url}` with zero requests. Courtesy 2 s,
  concurrency 1. Login prefix `/accounts/sign_in` gives `auth_required`; HTTP
  404 (a stock Rails error page) gives `not_found`. The shared challenge table
  applies (none observed; `robots.txt` is the commented-out Rails stub). §3.2
  redirects apply; a redirect to another problem or path is
  `unrecognized{redirect}`. Submit prints
  `https://train.nzoi.org.nz/problems/<n>/submit` and never requests it. No
  bulk selection.
- **Title:** exactly one `div#main-page-title-box` containing exactly one `h1`,
  otherwise `unrecognized{markers}`. Collapse the `h1` text (entities decoded);
  it does not contain the id. Empty or over 1024 UTF-8 bytes gives an
  unavailable title and `title_unparsed`. The `<title>` element is ignored.
- **Header lines:** exactly one `div#main-container`. A label is a `b` direct
  child of it whose collapsed text is `Input:`, `Output:`, `Memory limit:` or
  `Time limit:`; its value is the collapsed text node that immediately follows
  the `b` (up to the next `br`; no text node gives the empty value). `Time
  limit:` and `Memory limit:` must each occur exactly once, otherwise
  `unrecognized{markers}`. Exactly one `div.statement` that is a direct child
  of a `div.tab_box` is also required (`unrecognized{markers}`).
- **Limits:** time is `<decimal> seconds` (or `second`), memory is
  `<integer> megabytes` (or `megabyte`), with one space, lower-case units and
  no sign. Time converts exactly to whole positive milliseconds; a fractional
  millisecond, zero, an unknown unit or a value over 2^53 gives
  `limits_unparsed{time_ms}`. Memory is the integer × 2^20 bytes (as Codeforces
  §8.7); a fraction, zero, an unknown unit or a value over 2^53 gives
  `limits_unparsed{memory_bytes}`. The two fields are independent.
- **I/O:** every observed page says exactly `Standard Input (stdin)` and
  `Standard Output (stdout)`. Any `Input:` or `Output:` line with another value
  (including an empty one) is `unsupported{file_io}`, decided after recognition
  and before sample parsing or publication (as Codeforces §8.7 and USACO
  §8.18). A missing `Input:` or `Output:` line counts as standard I/O.
- **Statement text and hints:** the statement is `div.statement`. A formula is
  a `span.MathJax_Preview` followed by `script[type="math/tex"]`; hint text
  uses the script's TeX and drops the preview subtree, so each formula appears
  once. Other scripts are dropped. The shared English tolerance and
  multiple-answer tables run on the statement text only. No interactive,
  output-only, special-judge or tolerance marker exists: kind is always batch,
  with no checker or attachment. Statement `h3` headings such as `Sample Input
  1:` or `Sample One` and statement `pre > code` blocks are explanation or
  pseudocode and never samples.
- **Samples:** a `ul.samples` that is a sibling of `div.statement` (zero or
  one; several give `unrecognized{markers}`). Each direct `li` child, in
  order, is one sample and has exactly one direct `div.input` and one direct
  `div.output`. Each has exactly one `h3` whose collapsed text is `Sample
  Input <k>` / `Sample Output <k>`, with k the 1-based `li` position, and
  exactly one `div.highlight` with exactly one direct `pre` child. The `pre`
  is Pygments output (an empty leading `span`, then one `span#line-<j>` per
  line, each ending in a newline); its sample bytes are the §7 canonical
  bytes of its text. Any malformed `li` (missing or duplicate side, heading
  text or number mismatch, missing or duplicate `pre`) gives
  `parser_failure{pairing}`. No `ul.samples`, or no `li`, gives zero samples
  and `no_samples`. More than 64 `li` give `parser_failure{too_many_samples}`
  before any `li` is parsed. Shared sample size caps apply.
- **Fixtures:** `tests/fixtures/sites/nzoi/`, written from scratch (invented
  titles, statements and samples) by `scripts/nzoi_fixtures.py`; all pairs
  within a case differ.

### 8.36 infoarena

- **Access and identity:** token `infoarena`, exact request host `infoarena.ro`.
  Accept input `www.infoarena.ro` too, but never request it. Normalize host
  case and HTTP to HTTPS. Only `/problema/<slug>` with slug
  `[a-z0-9][a-z0-9_-]{0,53}`; ignore one trailing slash, query and fragment
  (including `?action=attach-list`). Identity `infoarena:<slug>`, key
  `infoarena-<slug>` (at most 64 bytes), site path
  `problems/infoarena/<slug>` (flat `problems/infoarena-<slug>`).
  Canonical URL and the one logical GET are
  `https://infoarena.ro/problema/<slug>`. Submit displays this same URL;
  the submit form is on the problem page. No bulk or contest identity.
- **Refusals before HTTP:** `/concursuri…` and `/runda/…` (also `/runda`)
  are wiki pages without labelled problem lists →
  `unsupported{contest_no_parser}`. `/arhiva…`, `/monitor`, `/login`,
  `/utilizator/…` and every other path → `unsupported{url}`. Invalid slugs,
  including 55 bytes, are refused without requests.
- **Transport:** courtesy 2 s, concurrency 1; shared dispatcher, permits,
  cache/offline, budgets, backoff and sample/body caps. Login prefix `/login`
  → `auth_required`. A redirect to this problem's own path with query pair
  `action=edit` means the wiki offered to create an unknown page →
  `not_found`, without following it (one exchange for the usual HTTP 302).
  Other same-site redirects follow §3.2; another problem is
  `unrecognized{redirect}` before requesting it. Shared Cloudflare table
  (§8.5); robots.txt has Cloudflare content signals and no rules. No challenge
  was observed. Ignore Rocket Loader's rewritten script `type` attributes.
  Charset is UTF-8 via header and meta. `--from-html` is supported (§8.31).
- **Scope and markers:** require unique `div#main`, one `h1` and exactly one
  `div.wiki_text_block` inside it; otherwise `unrecognized{markers}`.
  The logo's `h1` outside `#main` and sidebar `table.form` outside the wiki
  block are ignored. Collapse title text, ignoring its terminal `<br />`;
  empty or over 1024 UTF-8 bytes → unavailable title and `title_unparsed`.
  The first direct child `table` of the wiki block is metadata. Read `td`
  label/value pairs per row (one row may have two pairs); labels may contain
  `strong`. Collapse labels and map comma-below `ș`/`ț` to cedilla `ş`/`ţ`.
  Each required label below must occur exactly once; missing or duplicate
  → `unrecognized{markers}`. Other labels are ignored.

  | Marker / label | Interpretation |
  |---|---|
  | `Fişierul intrare/ieşire:` | Split value on first comma, trim both sides; no comma or empty side → `unsupported{file_io}`. Input `stdin` and output `stdout` denote standard I/O. Other sides use C64/config §6.2 validation, including portable name collisions; invalid → `unsupported{file_io}`. |
  | `Timp execuţie pe test` | Decimal seconds followed by ` sec`, exactly representable as whole positive milliseconds; malformed, fractional-ms, zero or overflow → `limits_unparsed{time_ms}`. Thus `1.25 sec` → 1250 and `0.025 sec` → 25. |
  | `Limită de memorie` | Positive integer followed by ` kbytes`, checked ×1024 bytes; malformed, zero or overflow → `limits_unparsed{memory_bytes}`. `256000 kbytes` → 262144000 bytes. |
  | `table.example` inside wiki block | Sample tables in document order; first `tr` is a header and ignored, remaining rows require two `td` in input/output order. |

- **I/O and kind:** report validated file-I/O names through §8.1. New problems
  receive `[config] io = { input = "<slug>.in", output = "<slug>.out" }`
  and `file_io_recorded` per C64; omit standard sides and omit `io` entirely
  for `stdin, stdout`. Refetch preserves user configuration and can report
  `file_io_changed`. Kind is always `batch`; no interactive, output-only or
  grader marker was seen. Run shared English tolerance/multiple-answer
  tables on wiki-block text, producing hints only.
- **Sample bytes:** split cell content at each `br`; discard source CR/LF
  within each line, decode entities, preserve inner spaces, trim only ASCII
  spaces/tabs from each line's edges, drop trailing empty lines, join with
  LF and finish with one LF. A cell without a final `br` is handled identically.
  Empty cells or rows with the wrong number of cells →
  `parser_failure{pairing}`. No example table → zero samples and `no_samples`.
  At most 64 pairs across all tables; more → `parser_failure{too_many_samples}`.
  This table-cell extraction is a site-specific stage before §7's final LF.
- **Fixtures and coverage:** synthetic HTML under
  `tests/fixtures/sites/infoarena/`, generated from scratch by
  `scripts/infoarena_fixtures.py` from this description; no real page copied.
  All pairs in a case differ. SI-40.01–SI-40.08 (§10.40) cover identity,
  markers, file I/O, samples, limits, redirects, storage and shared transport.

### 8.37 Acepta el Reto

- **Access and identity:** token `aceptaelreto`, exact request host
  `aceptaelreto.com`. Accept input host `www.aceptaelreto.com` but never
  request it; HTTP input becomes HTTPS. Problem path is exactly
  `/problem/statement.php` with exactly one `id` parameter, in any order.
  Ignore unrelated parameters (including `potw`) and fragments; missing or
  repeated `id` gives `unsupported{url}`. Native grammar is
  `[1-9][0-9]{2,5}` (100–999999). Identity `aceptaelreto:<n>`, key
  `aceptaelreto-<n>`, site path `problems/aceptaelreto/<n>` and flat path
  `problems/aceptaelreto-<n>`. No contest identity or bulk fetch.
- **Static input alias:**
  `/pub/problems/v<vvv>/<nn>/st/statements/<Language>/index.html`, with
  exactly three volume digits, two index digits and a nonempty language
  segment, resolves to native `vvv*100+nn`, dropping leading zeros and
  validating the same native grammar. Thus `v001/00` becomes 100.
  `/problem/volumes.php` and `/problem/categories.php` (any query) give
  `unsupported{contest_no_parser}`: their JavaScript shells contain no
  problem ids. Every other path gives `unsupported{url}` before HTTP.
- **One logical request:**
  `GET https://aceptaelreto.com/problem/statement.php?id=<n>` supplies the
  whole problem. Retain the query in cache keys and provenance (§6).
  Submit displays `https://aceptaelreto.com/problem/send.php?id=<n>` only.
  Use the shared dispatcher, permits, budgets, cache/offline and cooldowns:
  spacing 2 s, concurrency 1. robots.txt returns 404 (no rules). Login is
  `POST /bin/login.php`; a redirect to any path starting `/bin/login`
  gives `auth_required` before following it. Other redirects use §3.2;
  another problem gives `unrecognized{redirect}`. Shared challenge table
  (§8.5), checked first; no challenge was observed. Strict UTF-8 header/meta
  decoding; HTML5 decodes named entities. `--from-html` is supported (§8.31).
- **Recognition and title:** exactly one each of `div#exercise`,
  `div#inputDescription`, `div#outputDescription`, `div#sampleIn` and
  `div#sampleOut`; missing or duplicate → `unrecognized{markers}`.
  With no `div#exercise`, collapsed page text containing
  `Problema no encontrado` means `not_found` even at HTTP 200; without
  that message it is `unrecognized{markers}`. Require exactly one
  `div.limits` inside `#exercise`. Select the last `h1` preceding
  `#exercise` in document order, skipping the earlier noscript banner by
  position. Collapse its text without stripping an id prefix. Missing,
  empty or over 1024 UTF-8 bytes → unavailable title and `title_unparsed`.
  Do not consult `<title>` or a heading after the exercise.

  | Marker / label | Interpretation |
  |---|---|
  | `div.limits small`, `Tiempo máximo:` | `[0-9]+(,[0-9]+)? s` or two such numbers joined by `-` and followed by ` s`; decimal comma, maximum of range endpoints. Require whole positive milliseconds with checked arithmetic; `2,000 s` → 2000, `0,500 s` → 500. Missing/duplicate label, dot decimal, wrong unit, sub-ms, zero or overflow → `limits_unparsed{time_ms}`. |
  | `div.limits small`, `Memoria máxima:` | Positive integer followed by ` KiB`, checked ×1024 bytes; `65536 KiB` → 67108864. Missing/duplicate label, malformed, zero or overflow → `limits_unparsed{memory_bytes}`. |
  | `div#sampleIn pre` and `div#sampleOut pre` | Exactly one nonempty `pre` in each container; otherwise `parser_failure{pairing}`. The whole blocks form one pair, even when the input contains several test cases. |

- **Kind, I/O and bytes:** always `batch` and standard/standard I/O.
  Run shared English tolerance/multiple-answer tables on exercise text;
  hints never change kind or checker. Canonical §7 `pre` bytes preserve
  leading spaces and trailing spaces on a line, decode entities, normalize
  LF and append a final LF. Do not trim or split the blocks into cases.
- **Fixtures:** synthetic pages written from scratch from this description
  under `tests/fixtures/sites/aceptaelreto/`, generated by
  `scripts/aceptaelreto_fixtures.py`. No real page copied; every pair within
  each fixture is distinct. SI-41.01–SI-41.08 (§10.41) cover identity,
  strict markers, title order, limits, bytes, redirects and shared storage.

### 8.38 ECNU Online Judge (EOJ)

- **Identity and access:** token `ecnu`, exact host `acm.ecnu.edu.cn`; HTTP
  input normalizes to HTTPS. Accept `/problem/<n>` with an optional trailing
  slash, native `[1-9][0-9]{0,5}`. Identity `ecnu:<n>`, key `ecnu-<n>`, site
  location `problems/ecnu/<n>` and flat location `problems/ecnu-<n>`.
  Canonical URL and the one logical request are
  `GET https://acm.ecnu.edu.cn/problem/<n>/`, retaining the site's slash.
  Ignore unrelated query parameters and fragments. `/problem/list/`, slug
  paths, index pages and all other paths give `unsupported{url}` before HTTP.
  `/contest/<c>/…` gives `unsupported{contest_no_parser}`: anonymous contest
  dashboards contain no tasks or labels. No contest identity or bulk fetch.
- **Shared transport:** dispatcher, permit, cache/offline, budgets, challenge
  and redirect rules apply unchanged. Courtesy spacing 2 s, concurrency 1;
  robots.txt is 404 (no rules). A redirect path starting `/login/` gives
  `auth_required`; another problem gives `unrecognized{redirect}` (§3.2).
  HTTP 404 gives `not_found` (the real unknown-problem response says
  `Oops! Page Not Found...`). Use the shared challenge table (§8.5); none
  was observed. Strict UTF-8; HTML5 handles pages with no doctype.
  `--from-html` is supported (§8.31). Submit only displays
  `https://acm.ecnu.edu.cn/problem/<n>/submit/`.
- **Recognition and title:** exactly one `h1.ui.header` (both classes), one
  `div.problem-header` and one `div.problem-body`; missing/duplicate markers
  give `unrecognized{markers}`. Collapse the heading, require `<n>. <title>`
  with the requested number, and strip that prefix. A mismatched number gives
  `unrecognized{markers}`; empty or over 1024 UTF-8 bytes after stripping gives
  `title_unparsed`. `<title>` is unused.

  | Marker / label | Interpretation |
  |---|---|
  | `div.problem-header p strong`, `单点时限:` | Value is the paragraph's collapsed text after the label: decimal seconds followed by ` sec`, checked whole positive milliseconds (`2.0 sec` → 2000). Missing/malformed, fractional ms, zero or overflow → `limits_unparsed{time_ms}`. |
  | `div.problem-header p strong`, `内存限制:` | Positive integer followed by ` MB`, checked ×2^20 bytes (`256 MB` → 268435456). Missing/malformed, zero or overflow → `limits_unparsed{memory_bytes}`. |
  | Duplicate time or memory label in the header | `unrecognized{markers}`; statement `p > strong` labels never participate. |
  | `div.problem-body div.example` | Ordered pairs; exactly one `div.input` and one `div.output`, each with exactly one `pre.sample-content`, else `parser_failure{pairing}`. More than 64 → `parser_failure{too_many_samples}`. |
  | `div#problem-tag` tag links/labels | Exactly collapsed `interactive` means kind `interactive`, samples `[]`, warning `interactive_samples_skipped`, without `no_samples`. Other tags leave kind `batch`. |

- **Statement and bytes:** standard/standard I/O. Run the shared English
  tolerance/multiple-answer tables on `problem-body` text; MathJax `$...$`
  remains ordinary text. No special-judge marker. Noninteractive pages with
  no examples have zero samples and `no_samples`, including description-only
  pages without input/output headings. Samples use §7 bytes: HTML5 removes
  the first LF immediately after `<pre>`, entities decode, NBSP becomes a
  space, line endings normalize, nonempty samples receive a final LF, and
  existing blank lines remain. Do not fetch statement resources or submit.
- **Fixtures:** synthetic, written from scratch in `tests/fixtures/sites/ecnu/`
  by `scripts/ecnu_fixtures.py`, with explicit UTF-8 text I/O and byte-exact
  attributes. Every sample pair within a case differs. SI-42.01–SI-42.09
  (§10.42) cover parser, transport and publication contracts.

### 8.39 NTHU Online Judge (Django NTHUOJ)

- **Identity/access:** token `nthu`, exact host `acm.cs.nthu.edu.tw`. Accept
  `/problem/<n>/` with an optional input trailing slash, native
  `[1-9][0-9]{0,5}` (sparse ids). HTTP becomes HTTPS; query and fragment
  are ignored. Identity `nthu:<n>`, key `nthu-<n>`, site location
  `problems/nthu/<n>` (flat `problems/nthu-<n>`). Canonical URL and the
  one logical GET are `https://acm.cs.nthu.edu.tw/problem/<n>/`.
  `/contest/<c>/…` is `unsupported{contest_no_parser}`: inline contest
  problems have no labels. `/problem/partial/…`, `/problem/` listings and
  all other paths are `unsupported{url}` before HTTP. No bulk selection.
- **Transport:** UTF-8; standard shared dispatcher, 2 s spacing and
  concurrency 1, permit/cooldown, cache/offline, budgets, caps and §3.2
  redirects. robots.txt returns 404 (no rules). A redirect starting
  `/users/login/` is `auth_required`; HTTP 404 is `not_found` (real pages
  have `<title>404</title>` and `problem <id> does not exist`). Shared
  challenge table applies; none observed. Submit only displays
  `https://acm.cs.nthu.edu.tw/users/submit/<n>`; never fetches it.
- **Recognition/title:** unique `div.pname > h2`; collapse text, trim
  Unicode whitespace including NBSP, require the requested `<n> - ` prefix
  and strip it. A mismatched number/prefix is `unrecognized{markers}`.
  Empty or over-1024-byte titles give unavailable title and `title_unparsed`.
  Require the unique hidden modal id `limit_<n>`; missing/duplicate markers
  are `unrecognized{markers}`.
- **Limits:** modal table case rows have `Case <k> | <decimal> sec | <int> MB`;
  the case label is a `th` or `td` cell (real rows use `th`), the values are
  `td` cells. A row whose value cells are `th` is a header row (the real
  header row is an empty `td` followed by `th` cells).
  Take independent maxima: seconds × 1000 must be whole positive ms;
  MB × 2^20 must be positive bytes (exact arithmetic, at most 2^53).
  Zero rows or any malformed cell makes that field unavailable with
  `limits_unparsed{time_ms}` / `limits_unparsed{memory_bytes}`. A malformed
  row shape/case label makes both unavailable. Header rows are excluded.
- **Sections/kind:** flat `h3` headings `Description`, `Input`, `Output`,
  `Sample Input`, `Sample Output`, optional `Partial Judge Code` /
  `Partial Judge Header`, then `Tags`. Run shared English tolerance and
  multiple-answer tables on Description/Input/Output only, excluding samples
  and Tags. Either partial-judge heading means linking against the judge's
  own main: `unsupported{kind}` before sample parsing or publication. The
  partial `.c`/`.h` links are login-gated and never fetched. Otherwise batch,
  standard I/O; no interactive/special-judge markers exist.
- **Samples:** require exactly one `textarea` id `<n>_sampleIn` and one
  `<n>_sampleOut`, else `unrecognized{markers}`. HTML5 text decodes entities
  and drops one opening newline; §7 normalizes CRLF/CR to LF and adds final
  LF. One pair even if it contains several cases. Both empty → zero pairs
  and `no_samples`; exactly one empty → `parser_failure{pairing}`.
- **Integration:** shared publication, status, fsck and both layouts; saved
  HTML is supported. Synthetic pages under `tests/fixtures/sites/nthu/` are
  invented by `scripts/nthu_fixtures.py`, explicitly UTF-8 with exact CR bytes
  protected by `.gitattributes`; no repeated sample pairs. See §10.43.

### 8.40 Dotcpp (C语言网)

- **Identity/access:** token `dotcpp`, accepted input hosts `www.dotcpp.com`
  and `dotcpp.com`; normalize HTTP to HTTPS and discard query/fragment.
  Only `/oj/problem<n>.html` with native `[1-9][0-9]{3,5}` is supported
  (real ids start at 1000). Identity `dotcpp:<n>`, key `dotcpp-<n>`, site
  location `problems/dotcpp/<n>` and flat location `problems/dotcpp-<n>`.
  Canonical URL and the single logical GET are
  `https://www.dotcpp.com/oj/problem<n>.html`. Real pages carry a matching
  `rel=canonical`; the numbered heading binds the parsed page to the request.
  Never request the apex (which redirects to www). `/contest/…` and
  `/oj/contest…` give `unsupported{contest_no_parser}`: anonymous pages are
  password-protected or have no task list. Every other path, including
  `/oj/status…`, `/oj/problemstatus…`, `/oj/showsource.php` and
  `/contestrank…`, gives `unsupported{url}` before HTTP. No bulk selection.
- **Shared transport:** 2 s courtesy spacing and concurrency 1; shared
  dispatcher/permit, cooldown, cache/offline, budgets, caps and fsck/status
  behavior. robots.txt permits problem pages but disallows `/?*`; initial
  requests never have queries and query-bearing redirects are refused with
  `unrecognized{redirect}` before following. A redirect starting `/user/login`
  is `auth_required`, including when it has a query. Shared challenge table
  applies. The Aliyun edge set `acw_tc` without an observed interstitial;
  cookies are never stored or sent. UTF-8, no BOM in the observed pages;
  shared charset rules apply. `--from-html` is supported. Submit support is
  omitted: no submit form was established from the supplied observations.
- **Recognition/title:** require exactly one `h1.subtitle`, collapse its
  text and require `题目 <n>:` with the requested number, else
  `unrecognized{markers}`. Strip the prefix and keep bracket tags. Empty or
  over 1024 UTF-8 bytes after stripping gives `title_unparsed`; `<title>` is
  unused. A 200 page without `h1.subtitle` whose `div.div_errorbox` text
  contains `找不到这个问题` is `not_found`; other notices or missing markers
  are `unrecognized{markers}`. Require a unique
  `main.row_detail div.article-text` statement container and at least one
  `div.panel_prob`. Panels are not checked further: real sample panels hold
  an input and an output heading, and the tag panel has none (real-page
  cases, 2026-12-26).

  | Marker / label | Interpretation |
  |---|---|
  | `span.tooltip-test`, `时间限制:` | Visible text after the title within its container, with non-breaking spaces read as spaces (real spans start with one) and then collapsed; `<decimal>s`; checked whole positive milliseconds. Missing/malformed, fractional ms, zero or overflow → `limits_unparsed{time_ms}`. Ignore per-language `title` attributes. |
  | `span.tooltip-test`, `内存限制:` | Same scope; `<int>MB`, checked positive integer ×2^20 bytes. Missing/malformed, zero or overflow → `limits_unparsed{memory_bytes}`. |
  | Duplicate time or memory label | `unrecognized{markers}`. Sidebar limits never participate. |
  | `div.input` / `div.output` inside the statement | Document order, alternating input first; each must have exactly one `pre.sampledata`. Missing/duplicate pre or unpaired/misordered side → `parser_failure{pairing}`. More than 64 pairs → `parser_failure{too_many_samples}`. |

- **Statement and bytes:** always batch, standard/standard I/O. Run shared
  English tolerance/multiple-answer tables on panel text (题目描述,
  输入格式, 输出格式, 提示); hints do not change kind/checker. Samples use §7:
  decode entities, CRLF/CR → LF, append final LF when missing, preserve spaces.
  Literal `无` is a sample, not a missing-sample marker. No pairs means zero
  samples and `no_samples`. Sidebar/navigation sample elements outside
  `main.row_detail div.article-text` are ignored.
- **Fixtures:** invented UTF-8 pages in `tests/fixtures/sites/dotcpp/`, generated
  by `scripts/dotcpp_fixtures.py` with explicit UTF-8 text I/O. `.gitattributes`
  preserves sample CRLF bytes. Every sample pair within a case is distinct.
  SI-44.01–SI-44.09 (§10.44) cover parser, access and shared workflow behavior.

### 8.41 HUSC (coder.husc.edu.vn, fl theme)

HUSC is a Vietnamese DMOJ fork with independent markup parsing in
`src/sites/husc.rs`. Resolution and transport follow §8.11 where specified;
the DMOJ and laptrinhonline parsers and their behaviour are unchanged.

- **Access and identity (SI-45.01):** token `husc`, exact host
  `coder.husc.edu.vn`. Only `/problem/<code>` resolves; codes match
  `[a-z0-9]{1,20}` exactly as written. Shared optional trailing-slash,
  query/fragment normalization and HTTP → HTTPS rules apply. Identity
  `husc:<code>`, key `husc-<code>`, site location `problems/husc/<code>`
  (flat `problems/husc-<code>`). Canonical URL and the one logical GET are
  `https://coder.husc.edu.vn/problem/<code>`. `/contest/<key>` and descendants
  give `unsupported{contest_no_parser}`: anonymous visitors cannot see task
  lists. PDF, pdfdata, submit, problems, user, API and all other paths give
  `unsupported{url}` with zero requests. No contest identities or bulk parser.
- **Transport (SI-45.02):** shared dispatcher, 2 s spacing and concurrency 1,
  cache/offline, body caps, invocation budgets, fsck/status/layout and UTF-8
  decoding. §8.11's `/accounts/login` prefix gives `auth_required`, HTTP 404
  gives `not_found` (including the real heading `Không tìm thấy trang`), shared
  Cloudflare markers give `challenge`, and redirect to another problem gives
  `unrecognized{redirect}` before following it. Standard DMOJ robots rules
  permit `/problem/<code>`. No cookies, credentials, PDF or API requests.
  Submit displays `https://coder.husc.edu.vn/problem/<code>/submit` only.
- **Recognition and title (SI-45.03):** exactly one
  `h1.fl-page-header__title`, collapsed with the shared helper; empty or
  over 1024 UTF-8 bytes gives unavailable title and `title_unparsed`.
  Exactly one `div.fl-problem-statement__text` is required. If it is absent
  and `/pdfdata/` occurs anywhere in the source (including viewer scripts,
  attributes or comments), give `unsupported{statement_attachment}` after
  that one exchange, never requesting the PDF. Without either statement or
  PDF reference, give `unrecognized{markers}`. Duplicate title/statement
  markers also give `unrecognized{markers}`. A text statement may link a PDF.
- **Limits (SI-45.04):** `div.fl-stat` blocks contain `dt` labels and `dd`
  values. Labels are `Giới hạn thời gian` / `Giới hạn bộ nhớ`, or English
  `Time limit` / `Memory limit`. Duplicate labels, including across locales,
  give `unrecognized{markers}`. Missing labels or missing/ambiguous/malformed
  values leave that limit unavailable with `limits_unparsed{time_ms}` or
  `limits_unparsed{memory_bytes}`. Time accepts decimal comma or dot and
  optional spacing before `s`: `3,0 s`, `3.0 s`, `1.5 s`, `1s`. Only whole
  positive milliseconds in the shared checked quantity range are accepted.
  Memory is a positive integer followed by `M`/`MB` × 2^20, `K`/`KB` × 2^10
  or `G`/`GB` × 2^30, with optional spacing; `256 MB` and `512M` are valid.
- **Kind, I/O and hints (SI-45.05):** standard I/O on every parsed problem.
  §8.11's English interactive phrase on statement text gives interactive,
  zero samples and `interactive_samples_skipped`; otherwise batch. Shared
  English tolerance and multiple-answer tables give the same hint warnings.
- **Samples (SI-45.06):** traverse every `div.fl-sample` within the statement
  in order. Each has one `div.fl-sample__head` containing one `h5`; its
  collapsed label is `Sample Input <k>` / `Sample Output <k>` or unnumbered
  (case-insensitive, as §8.11). The `pre` must be the next **element sibling
  of the head div**, never a sibling of the `h5` inside it. Canonical bytes
  use §7's shared helper. Alternate input then output under §8.11's dmoj.ca
  numbering rules: numbered pairs are 1, 2, … with equal numbers in a pair;
  numbering cannot mix with unnumbered labels. Missing/ambiguous heads,
  headings or pre, malformed labels/numbers, two inputs, output first and
  a dangling input give `parser_failure{pairing}`. No samples gives
  `no_samples`; more than 64 pairs gives `parser_failure{too_many_samples}`.
- **Fixtures (SI-45.07):** `tests/fixtures/sites/husc/` is synthetic, written
  from scratch, reproducible by `scripts/husc_fixtures.py`. Samples within
  each fixture are distinct. UTF-8 reads/writes are explicit; byte-exact CR,
  CRLF, NBSP, entity, br, space, blank-line and empty-answer coverage is
  marked `-text` in `.gitattributes`. Saved pages are supported (§8.31).

### 8.42 Algotester

- **Identity and access (SI-46.01):** token `algotester`, exact host
  `algotester.com`, native `[1-9][0-9]{0,6}`. Existing forms
  `/ArchiveProblem/DisplayWithFile/<n>` and
  `/ArchiveProblem/DisplayWithEditor/<n>`, optionally prefixed `/<ll>`
  (two lower-case letters), keep the same identity `algotester:<n>`, key
  `algotester-<n>`, site path `problems/algotester/<n>` and flat path
  `problems/algotester-<n>`. Both input schemes, one trailing slash and
  ignored query/fragment follow the existing normalization. The canonical
  URL and one logical GET are always
  `https://algotester.com/en/ArchiveProblem/DisplayWithFile/<n>`;
  `/uk/` and other accepted languages never change the request language.
  Existing `/<ll>/Contest/…` and `/<ll>/ContestProblem/…` forms remain
  `unsupported{contest_no_parser}` with zero requests. No contest identities
  or enumeration. Other paths and invalid natives give `unsupported{url}`.
- **Transport (SI-46.02):** shared dispatcher, 2 s courtesy spacing,
  concurrency 1, §3.2 redirects, cache/offline, caps and budgets. robots.txt
  redirects to a 404 and supplies no rules; do not request it. Cloudflare
  uses the shared challenge table, checked before page recognition. A
  redirect whose path contains `/Account/LogIn` gives `auth_required`
  without following it. HTTP 404 gives `not_found`. UTF-8 and §7 apply.
  Submit displays the canonical problem URL; its submit form is on the page.
  `--from-html` is supported (§8.31).
- **Recognition/title (SI-46.03):** the statement is the unique
  `div.statement-html` inside the element with id `block-html`; real pages
  also hold the editorial tab's `div.statement-html` inside
  `#block-html-analysis`, which is never read. Without `#block-html`, a
  single `div.statement-html` is accepted; anything else is
  `unrecognized{markers}`.
  If none exists and collapsed page text contains `Entry Not Found`, return
  `not_found` (observed unknown ids answer 200 with a `div.box-danger`
  containing `h4 Entry Not Found`). Without either, return
  `unrecognized{markers}`. Require exactly one `h1.problem-name` inside the
  statement. Collapse its text; empty or over 1024 UTF-8 bytes means an
  unavailable title and `title_unparsed`. Duplicate statement or title
  markers also give `unrecognized{markers}`.
- **Limits (SI-46.04):** take the first `i` inside the statement whose
  collapsed text starts with `Limits:`. Format:
  `Limits: <decimal> sec., <int> MiB`. Time converts exactly to whole
  positive milliseconds in the shared checked range; fractional ms, zero,
  malformed and overflow values are unavailable. Memory is a checked
  positive integer, `MiB` or `MB` × 2^20, or `KiB` × 2^10 bytes.
  Missing/malformed fields give `limits_unparsed{time_ms}` or
  `limits_unparsed{memory_bytes}` independently; a missing/malformed line
  leaves both unavailable. Later matching lines are ignored.
- **Statement/kind (SI-46.05):** plain `h1` section headings are `Input`,
  `Output`, `Constraints`, `Samples`; legend uses `p.preserve-formatting`,
  with TeX in `span.math.inline` as `\(..\)`. Use statement text excluding
  the samples table for the shared English tolerance/multiple-answer tables.
  Standard/standard I/O, batch kind, no checker or attachment. If this text
  contains the shared case-insensitive English phrase
  `this is an interactive problem`, set interactive and skip samples with
  `interactive_samples_skipped`; malformed rows then do not fail parsing.
- **Samples (SI-46.06):** the unique `table.sample-test-table` supplies
  `tr.sample-test-content` rows in order. More than one
  such table on the page gives `unrecognized{markers}`. Each sample row
  requires exactly one `td` with id `i_<k>` and one with id `o_<k>`, with
  matching nonempty suffixes of digits and underscores (real ids join two
  numbers, `i_70543_73425`); otherwise `parser_failure{pairing}`.
  Descendant cell text uses §7: entities decoded, `br` → LF, CRLF/CR → LF,
  NBSP → space, final LF when needed, empty sides retained. More than 64
  rows gives `parser_failure{too_many_samples}`. No table or no sample rows
  means zero samples and `no_samples` for batch problems.
- **Fixtures (SI-46.07):** invented pages written from scratch in
  `tests/fixtures/sites/algotester/`, reproducible with
  `scripts/algotester_fixtures.py`. Explicit UTF-8 text reads/writes,
  distinct sample pairs per page and `.gitattributes -text` preserve exact
  bytes. Real-page observations: problem 40500 and three unknown-id pages,
  2026-12-26; no real statement text is vendored.

### 8.43 Informatics (informatics.msk.ru)

- **Identity/access (SI-47.01):** token `informatics`, exact host
  `informatics.msk.ru`, native `[1-9][0-9]{0,6}`. Keep the existing problem
  forms `/mod/statements/view.php?…chapterid=<n>` and
  `/mod/statements/view3.php?…chapterid=<n>`; `id` and other unrelated query
  parameters are ignored, repeated `chapterid` is refused. Identity
  `informatics:<n>`, key `informatics-<n>`, site path
  `problems/informatics/<n>`, flat path `problems/informatics-<n>`.
  Canonical problem URL is always
  `https://informatics.msk.ru/mod/statements/view.php?chapterid=<n>`.
  No contest identity, enumeration or bulk selection.
- **Transport (SI-47.02):** one logical GET of
  `https://informatics.msk.ru/py/problem/<n>/json`. The Moodle page is a
  JavaScript shell carrying the number as `data-problem-id`; never request
  it. Cache key and provenance `url` are the API URL, as for CodeChef.
  Shared verified TLS, cache/offline, challenge table, caps and budgets;
  UTF-8 JSON. Courtesy spacing **10 s**, concurrency **1**, following the
  observed robots.txt `Crawl-delay: 10`; do not fetch robots.txt at runtime.
  A redirect to a `/login` prefix gives `auth_required` without a target
  request. Other redirects stay within the same problem's API path
  (one trailing slash and ignored query accepted); Moodle or another id
  gives `unrecognized{redirect}`. Submit displays only the canonical
  problem URL. `--from-html` is refused with `unsupported{from_html}`:
  the saved shell contains no statement.
- **JSON recognition/title (SI-47.03):** HTTP 404 gives `not_found`. A 200
  body that is not JSON, a non-object JSON value, or a problem whose numeric
  `id` differs from the requested number gives `unrecognized{markers}`.
  An error object with neither `name` nor `content` gives `not_found`.
  Unknown-id responses were not observed; this error-object rule is a
  conservative contract, covered by synthetic fixtures. For a problem,
  require string `name` and `content`. Collapse `name`; an empty title or
  one over 1024 UTF-8 bytes is unavailable with `title_unparsed`.
- **Limits (SI-47.04):** positive numeric `timelimit` in seconds converts
  to whole milliseconds (within the shared checked 2^53 range). Round to
  nearest ms only for an exact 0.001-second multiple within binary float
  error; fractional milliseconds are unavailable. `memorylimit` is a
  positive integer byte count within the stored integer range. Absent keys
  leave the respective fields unavailable **without warning** (some tasks
  state limits only in prose). Present but invalid values, including null,
  zero, negatives and strings, give independent
  `limits_unparsed{time_ms}` / `limits_unparsed{memory_bytes}` warnings.
- **Statement/kind/I/O (SI-47.05):** parse `content` through the shared
  HTML parser and apply the shared English tolerance/multiple-answer tables
  to its text. Russian prose rarely matches. `output_only: true` gives
  kind `output_only` as for Project Euler, otherwise `batch`. There are no
  file-name, checker or interactive keys; record standard input/output,
  no checker and no attachment. `languages` does not affect parsing.
- **Samples (SI-47.06):** parse `sample_tests_html` through the shared HTML
  parser. Every `div.sample-test`, in DOM order, requires exactly one
  descendant `div.input` and one `div.output`, each containing exactly one
  `pre.content`. Missing/duplicate sides or pre elements give
  `parser_failure{pairing}`. Extract each pre using §7, retaining empty
  sides and order. Missing or empty `sample_tests_html` gives zero samples
  and `no_samples`, except output-only tasks do not require samples and get
  no `no_samples` warning. More than 64 gives
  `parser_failure{too_many_samples}`. A present non-string sample field is
  also `parser_failure{pairing}`; shared sample size caps apply.
- **Fixtures (SI-47.07):** responses for ids 1, 100 and 1000 were observed
  on 2026-12-26; no real statement is vendored. Invented JSON in
  `tests/fixtures/sites/informatics/` is written from scratch by
  `scripts/informatics_fixtures.py`. Explicit UTF-8 text reads/writes,
  distinct pairs and `.gitattributes -text` preserve sample bytes.

### 8.44 HackerEarth practice

- **Identity/access (SI-48.01):** token `hackerearth`, input hosts
  `www.hackerearth.com` and `hackerearth.com`. Keep the existing grammar:
  `/problem/<k>/<slug>/` and `/practice/<…>/practice-problems/<k>/<slug>/`
  identify `hackerearth:<slug>`, where k is `algorithm` or `approximate` and
  slug matches `[a-z0-9][a-z0-9-]{0,51}`. Ignore one trailing slash, query and
  fragment as before. Canonical URL remains
  `https://www.hackerearth.com/problem/<k>/<slug>/`. Key
  `hackerearth-<slug>`, site path `problems/hackerearth/<slug>`, flat path
  `problems/hackerearth-<slug>`. Challenge natives `<contest>.<slug>` remain
  `unsupported{no_parser}` before HTTP (§8.26), and contest/list forms remain
  `unsupported{contest_no_parser}`. No contest identities or bulk selection.
- **Transport (SI-48.02):** one logical GET of the canonical legacy URL,
  HTTPS wire host `www.hackerearth.com`, 2 s courtesy, concurrency 1, UTF-8.
  The observed 307 points to the full practice path. Under §3.2 accept a
  same-host target ending `/practice-problems/<k>/<slug>/` with unchanged k
  and slug, independently of category segments or the public input grammar.
  Different slug or k gives `unrecognized{redirect}` before following. For 301/302/307/308,
  exactly `/practice/` is `not_found` without following; the observed body
  `NEXT_REDIRECT;replace;/practice/;308` is not read. A path or query containing
  `login` is `auth_required` before following (including decoded query keys);
  robots.txt disallows `*?login=` and such URLs are never requested. HTTP 404
  gives `not_found`. Shared challenge markers apply; none were observed.
  Cache and provenance retain the final practice URL while `Problem.url`
  remains canonical. Submit displays only the canonical problem URL.
  `--from-html` is supported (§8.31).
- **Recognition/title (SI-48.03):** parse server-rendered HTML, never Next.js
  RSC scripts. The statement is the first `div` whose class list contains
  both `prose` and `prose-sm` (real pages hold a second one, the sample
  explanation); none gives `unrecognized{markers}`. Read the first
  main-content `h1` preceding that block; real pages have no `h1` and carry
  the title in a `span` with classes `text-foreground`, `text-lg` and
  `font-semibold`, used when no `h1` exists. Collapse whitespace;
  missing, empty or over 1024 UTF-8 bytes gives `title_unparsed`.
- **Limits (SI-48.04):** header chip spans have collapsed text `<t> s time`
  or `<t> sec time`, and `<m> MB memory`; the unit may follow the number
  without a space (real chips read `1s time` and `256MB memory`). Positive decimal seconds convert
  exactly to whole ms; memory is a positive integer MB × 2^20. Use checked
  arithmetic within the shared 2^53 range. Missing, duplicate, malformed,
  zero, sub-ms or overflowing fields independently give
  `limits_unparsed{time_ms}` or `limits_unparsed{memory_bytes}`.
- **Statement/kind (SI-48.05):** do not depend on Input/Input Format or
  Output labels, nor on the colon being inside/outside `strong`. Math is
  `span.mathjax-latex` containing `\(…\)` or plain text. Run shared English
  tolerance/multiple-answer tables on statement text only. Default batch;
  approximate k adds `multiple_answers_hint` once. The DMOJ English phrase
  `this is an interactive problem` selects interactive, skips sample parsing
  and adds `interactive_samples_skipped`. Standard I/O, no checker/attachment.
- **Samples (SI-48.06):** after the statement, find the heading with exact
  collapsed text `Examples` or `Example`; a heading is `h1`–`h6` or a `div`
  without element children whose class list contains `font-semibold` (real
  pages use such a `div`). Following `pre` elements whose
  class list contains `whitespace-pre-wrap` each require a preceding exact
  `Input` or `Output` label; pair in document order, input then output.
  Use §7 bytes (entities decoded, CRLF/CR → LF, final LF where needed).
  Do not read the sample explanation. Unpairable boxes give
  `parser_failure{pairing}`; over 64 pairs gives
  `parser_failure{too_many_samples}`. No Examples heading or zero boxes means
  zero samples and `no_samples` for batch problems.
- **Fixtures (SI-48.07):** invented HTML in
  `tests/fixtures/sites/hackerearth/`, rebuilt by
  `scripts/hackerearth_fixtures.py`. UTF-8 reads/writes are explicit,
  sample pairs within each case differ, and `.gitattributes -text` preserves
  CRLF fixtures. Public-page observations supplied for 2026-12-24/26; no real
  statement text is vendored. Private harness has 45 adapters; smoke has
  44 wire hosts and 56/58 full-corpus requests for one/two Library Checker
  examples. Three-week rotation keeps every group ≤24 requests.

### 8.45 Quera

- **Access and identity (SI-49.01):** token `quera`, exact wire host
  `quera.org`; input `www.quera.org` and HTTP normalize to the apex HTTPS
  URL. Only `/problemset/<pk>` with an optional trailing slash is supported;
  native `[1-9][0-9]{0,8}`. Identity `quera:<pk>`, key `quera-<pk>`, site
  location `problems/quera/<pk>`, flat location `problems/quera-<pk>`.
  Canonical, single logical GET and displayed submit URL are all
  `https://quera.org/problemset/<pk>`. Ignore query/fragment in identity.
  `/contest/…` belongs to a separate Django stack and returns
  `unsupported{contest_no_parser}`. Robots-disallowed `/dashboard/`,
  `/billing/`, `/accounts/`, `/employer/`, `/course/`, `/r/`,
  `/college/campaign/`, and every other path return `unsupported{url}`
  before HTTP. Courtesy spacing 2 s, concurrency 1. Accounts redirects
  return `auth_required`; HTTP 404 returns `not_found`; shared challenge
  tables and §3.2 precedence apply. UTF-8 only; saved HTML supported.
- **Recognition and kind (SI-49.02):** exactly one `script#__NEXT_DATA__`;
  otherwise `unrecognized{markers}`. Parse script text as JSON (malformed
  JSON → `parser_failure{metadata}`). Require object
  `props.pageProps.problem` with `pk` equal to the requested native (real
  pages carry it as a decimal string; a JSON integer is accepted too);
  missing/mismatched values return `unrecognized{markers}`. A nonempty
  `allowed_file_types` array whose entries (objects with a `label`, as on
  real pages, or plain strings) are all `Zip` returns
  `unsupported{kind}` during recognition, before samples or cache
  publication. Otherwise batch, standard I/O, no checker or attachment.
  `has_sample_test` does not control sample parsing.
- **Metadata (SI-49.03):** collapse `name`; empty or over 1024 UTF-8 bytes
  gives unavailable title and `title_unparsed`. Normalize description
  Markdown CRLF/CR → LF before parsing. Map Persian U+06F0–U+06F9 and
  Arabic-Indic U+0660–U+0669 digits to ASCII only when reading numbers;
  accept U+066B `٫` and `.` as decimal points. Before the first exact
  `----------` rule, require one list line `+ محدودیت زمان: <t> ثانیه`
  and one `+ محدودیت حافظه: <m> مگابایت`; `-` and `*` markers also work.
  Scale seconds ×1000 and MB ×2^20 with checked exact decimal arithmetic
  into positive integers ≤2^53. Missing, malformed, duplicate or out of
  range fields independently give `limits_unparsed{time_ms}` or
  `limits_unparsed{memory_bytes}`. Run the shared English tolerance and
  multiple-answer tables on the description.
- **Samples (SI-49.04):** level-2 `## ورودی نمونه` and
  `## خروجی نمونه` headings optionally followed by a space and a number
  (ASCII, Persian or Arabic-Indic). Numbers are labels, never identity.
  Only blank lines may separate each heading from its fenced block;
  backticks or tildes (at least three, with any info string) are accepted.
  The closing fence uses the same character and at least the opening
  width. Pair input then output in document order; heading-like content
  inside fences is sample data. Prose before a fence, two inputs, output
  first, missing/unclosed fences or a dangling input give
  `parser_failure{pairing}`. Preserve fence content exactly after newline
  normalization, including leading blank lines, spaces, tabs, entities
  and Unicode; append final LF where needed, retaining zero-byte empty
  samples. No sample headings gives zero pairs and `no_samples`.
  More than 64 gives `parser_failure{too_many_samples}`.
- **Fixtures and integration (SI-49.05):** invented UTF-8 fixtures under
  `tests/fixtures/sites/quera/`, rebuilt by `scripts/quera_fixtures.py`;
  page shapes supplied for 368743, 368740 and 3405 on 2026-12-26. No real
  statement is vendored. Text reads/writes specify UTF-8, pairs within each
  case differ, and `.gitattributes -text` preserves bytes. Shared dispatcher,
  permits, cache/offline, budgets, CLI status/fsck/layout and saved HTML
  apply. The private harness covers 45 adapters; live smoke covers 44 wire
  hosts, reserving 56/58 full-corpus requests with one/two Library Checker
  examples. Three-week rotation keeps each group ≤24 requests.

### 8.46 KOI Study (koistudy.net, Rhymix)

- **Identity and access (SI-50.01):** token `koistudy`, exact wire host
  `koistudy.net`; `www.koistudy.net` input and HTTP normalize to apex HTTPS.
  Only path `/prob_page` with exactly one `NO` query parameter resolves;
  order and unrelated query parameters are ignored. Repeated/missing `NO`
  or any other path, including `/comp…`, `/ksc…`, `/problems` and
  `/probCollection…`, gives `unsupported{url}` without requests. Contests
  are private and there are no labelled public task lists. Natives match
  `[1-9][0-9]{0,6}`; identity `koistudy:<n>`, key `koistudy-<n>`, site path
  `problems/koistudy/<n>` (flat `problems/koistudy-<n>`). Canonical URL and
  the one logical GET are `https://koistudy.net/prob_page?NO=<n>`; the query
  remains part of the cache key. Submit displays that same canonical URL.
- **Transport and failures (SI-50.02):** shared dispatcher, 2 s spacing,
  concurrency 1, UTF-8, body caps, cache/offline, budgets, fsck/status/layout
  and saved HTML (§8.31). robots.txt returns 404, so supplies no rules.
  HTTP 403 means a private problem or a problem outside this contest:
  `auth_required`, retaining the shared 403 cooldown. A redirect whose query
  contains `act=dispMemberLoginForm` gives `auth_required` before following.
  Shared challenge markers apply. With neither title nor data markers, a
  short page (at most 1024 visible-text UTF-8 bytes) containing
  `존재하지 않` gives `not_found`; other missing markers give
  `unrecognized{markers}`. No cookies or additional endpoints are used.
- **Recognition and title (SI-50.03):** exactly one `h1` inside `div.title`,
  collapsed including inline HTML; empty or over 1024 UTF-8 bytes gives
  `title_unparsed`. Exactly one `script#prob-data` contains a JSON object
  with string fields `background`, `input`, `output`, `ex`. Missing or
  duplicate script, invalid JSON, missing fields or wrong types give
  `unrecognized{markers}`. Background/input/output use the shared English
  tolerance/multiple-answer tables. Kind is batch with standard I/O.
- **Limits (SI-50.04):** the collapsed visible line matches
  `Time Limit: <t>(ms) | Memory Limit: <m>(MB)`, with optional spaces around
  colons and `|`. Values are positive integers; checked time in ms and
  memory MB × 2^20 must fit the shared 1..=2^53 range. Missing/malformed
  line gives `limits_unparsed{time_ms}` and `limits_unparsed{memory_bytes}`;
  syntactically valid but zero/overflow values warn for that field only.
- **Samples (SI-50.05):** normalize CRLF/CR in `ex` to LF. Only lines
  exactly `입력`, `출력` or `설명` introduce blocks ending at the next marker.
  Pair input then output in order; ignore explanation blocks, including
  trailing explanations. Remove trailing blank block lines, join by LF and
  append a final LF (an empty block is one LF). Preserve all other bytes,
  including literal `없음` input. No input/sample markers gives zero samples
  and `no_samples`; output before input, repeated input or dangling input
  gives `parser_failure{pairing}`. More than 64 pairs gives
  `parser_failure{too_many_samples}`.
- **Fixtures and integration (SI-50.06):** page shape supplied for public
  NO=1, 2, 10 and 100. Synthetic text is written from scratch under
  `tests/fixtures/sites/koistudy/` by `scripts/koistudy_fixtures.py`, with
  explicit UTF-8 and byte preservation via `.gitattributes -text`. Each
  case has distinct sample pairs. The private harness covers 45 adapters;
  smoke covers 44 wire hosts with 56/58 full-corpus requests for one/two
  Library Checker examples. Three-week rotation keeps each group ≤24.

### 8.47 Jutge (jutge.org)

- **Identity and URLs (SI-51.01):** token `jutge`, exact wire host
  `jutge.org`; accept input `www.jutge.org` but never request it. HTTP input
  normalizes to HTTPS. Only `/problems/<id>_<lang>` with one optional final
  slash resolves, where `<id>` is `P[0-9]{5}` and `<lang>` is one of `en`,
  `ca`, `es`, `fr`, `de`, `nl`. Queries and fragments are discarded. The
  identity has no language: `jutge:P10047`, key `jutge-P10047`, site path
  `problems/jutge/P10047` (flat `problems/jutge-P10047`). Translations are
  the same problem. The canonical URL and one logical GET retain the input
  language: `https://jutge.org/problems/<id>_<lang>`. Store that URL in
  `problem.toml`, so refetches use the recorded language, including problems
  available only in Catalan or Spanish. Resolving a bare identity with no
  recorded URL, e.g. `jutge:P10047`, defaults to `_en`. A later fetch from
  another language URL updates the stored URL like any metadata change;
  the identity and directory stay the same. Submit displays the canonical
  problem URL, retaining the stored language (default `_en` without a URL).
- **Supported family (SI-51.02):** only classic P problems are supported.
  A well-formed `G` problem (games, no samples), or any other letter family
  such as `X`, gives `unsupported{kind}` at resolution with zero requests.
  `/problems/<id>_<lang>/pdf`, `/zip` and all other paths give
  `unsupported{url}`. `/competitions` and descendants require login and
  give `unsupported{contest_no_parser}` without requests.
- **Transport and recognition (SI-51.03):** shared dispatcher, 2 s spacing,
  concurrency 1, UTF-8, cache/offline, budgets, caps and §3.2 redirects.
  robots.txt is an HTML page and supplies no rules. A redirect to `/login`
  gives `auth_required` without following; the shared challenge table takes
  precedence. A `div.alert-danger` containing `Wrong URL` with no statement
  gives `not_found` (unknown/private problems return HTTP 200, empty `h1`
  and `<title>Jutge.org - </title>`). Otherwise missing statement markers
  give `unrecognized{markers}`. Require exactly one `div#txt` containing
  `.statement-section` blocks (Input, Output, optional Hint).
- **Title, limits and hints (SI-51.04):** exactly one `h1.my-trim`, with
  exactly one `small` whose collapsed text equals the requested bare id;
  mismatch or missing/duplicate markers gives `unrecognized{markers}`.
  Collapse title text excluding `small`; empty or over 1024 UTF-8 bytes gives
  `title_unparsed`. Time and memory are both unavailable without warnings:
  the page publishes neither, and `/zip` is never requested. Kind is batch,
  with explicit standard I/O. Run the shared English tolerance and multiple
  answer tables on statement text only. Replace each MathML `math` subtree
  with its `annotation[encoding="application/x-tex"]` text in document
  order, dropping rendered MathML; unrelated encodings are ignored.
- **Samples (SI-51.05):** in the “Public test cases” panel, each
  `li.list-group-item` must contain one `.horizontal-view` block with exactly
  two `pre` elements, input then output. Ignore the repeating `.vertical-view`
  completely. Preserve order and §7 canonical bytes (decoded entities,
  normalized CRLF/CR, final LF); an existing empty `pre` is valid. Missing
  horizontal view, missing output or extra `pre` gives
  `parser_failure{pairing}`. No panel/items gives zero samples and
  `no_samples`; over 64 gives `parser_failure{too_many_samples}`.
- **Fixtures and integration (SI-51.06):** page shape supplied for public
  P10047_en, P10051_en and P10387_en on 2026-12-26. Synthetic fixtures in
  `tests/fixtures/sites/jutge/` are written from scratch by
  `scripts/jutge_fixtures.py`, explicitly UTF-8, distinct logical sample
  pairs, with `.gitattributes -text` preserving bytes. Saved HTML uses the
  same parser (§8.31); status/fsck/layout and both migrations use shared
  storage. The private harness covers 45 adapters; live smoke covers 44 wire
  hosts, with 56/58 full-corpus requests for one/two Library Checker examples.
  Three-week rotation keeps every group ≤24 requests.

### 8.48 HackerRank practice (www.hackerrank.com)

- **Identity and URLs (SI-52.01):** token `hackerrank`; hosts
  `www.hackerrank.com` and `hackerrank.com`. Preserve §8.26 recognition:
  `/challenges/<slug>[/problem]` and `/contests/master/challenges/<slug>[/problem]`
  resolve to `hackerrank:<slug>`, canonical
  `https://www.hackerrank.com/challenges/<slug>/problem`. Slugs are
  `[a-z0-9][a-z0-9-]{0,52}`, subject to the existing 64-byte derived key cap.
  HTTP, one trailing slash, queries and fragments normalize as before. Other
  contest challenge natives `<c>.<slug>` remain `unsupported{no_parser}` before
  HTTP or saved-page access: their data key and anonymous visibility are
  unverified. Contest/list forms remain `unsupported{contest_no_parser}`.
- **Transport (SI-52.02):** one logical GET of the canonical URL, UTF-8 only,
  courtesy spacing 2 s and concurrency 1. Never request `/rest/` or download
  endpoints. Shared challenge detection, status table (404 → `not_found`),
  redirect rules (§3.2), cache and budgets apply. Redirects to `/auth/login`
  or `/login` (including child paths) give `auth_required` without a target
  request. Submit displays the canonical problem URL. Saved HTML is supported.
- **Source and absence (SI-52.03):** require exactly one `script#initialData`.
  Percent-decode its text as UTF-8, preserving literal plus signs, then parse
  JSON. Missing/duplicate script, malformed encoding or invalid JSON gives
  `unrecognized{markers}`. Select only
  `community.challenges.challenge["master/<slug>"].detail` for the requested
  slug. A missing key with an element of class `pagenotfound-page` gives
  `not_found`; otherwise `unrecognized{markers}`. The real 404 page also has
  `og:url` `/404` and an empty challenge map; og:url alone is not authoritative.
- **Metadata and hints (SI-52.04):** collapse `detail.name`; empty or over
  1024 bytes gives unavailable title and `title_unparsed`. Time and memory
  limits are unavailable without warnings. Standard I/O, batch by default;
  `kind=code` and null `checker_program` do not discriminate. Concatenate
  `problem_statement`, `input_format`, `output_format`, `constraints`, allowing
  single-space fields; parse their older HTML fragments with the shared HTML
  parser and scan the resulting Markdown/HTML text with the shared English
  tolerance/multiple-answer tables. Never scan `body_html` for hints: its math
  is SVG. The DMOJ English interactive phrase gives interactive kind, zero
  samples and `interactive_samples_skipped`, without `no_samples`.
- **Samples (SI-52.05):** parse only `detail.body_html` with the shared HTML
  parser. In document order, elements of class `challenge_sample_input` and
  `challenge_sample_output` each contain exactly one `pre`, beneath a sample
  title and body wrapper. Plain `pre > code` and Pygments `div.highlight > pre`
  with spans are supported. Pair alternating inputs/outputs; missing or
  duplicate sides/pre give `parser_failure{pairing}`. Titles/numbers do not
  control identity. Other statement pre elements are never samples. Use §7
  bytes (entities decoded, trailing spaces kept, final LF); more than 64 pairs
  gives `parser_failure{too_many_samples}`; no blocks gives `no_samples`.
- **Function samples (SI-52.06):** input whose first line matches
  `^STDIN\s+Function\s*$` and second line contains only dashes/spaces is an
  annotated table. Drop both lines; on each remaining line retain text before
  the first run of at least two spaces, or the whole line if absent; trim
  trailing spaces. Single spaces inside values are significant. Otherwise,
  when every input line matches `^\s*[A-Za-z_][A-Za-z0-9_]*\s*=`, clear all
  sample pairs and publish with `samples_unparsed` and `no_samples`, as in
  §8.23. Outputs always retain their written bytes.
- **Fixtures (SI-52.07):** real hand-saved pages (four problems and a 404,
  2026-12-26) are private and are not needed to build or test the adapter.
  Public synthetic edge cases live in `tests/fixtures/sites/hackerrank/`,
  generated by `scripts/hackerrank_fixtures.py` using explicit UTF-8 text I/O
  and protected by `-text` attributes. Private harness covers 45 adapters.
  HackerRank is excluded from unattended live smoke because robots.txt asks
  AI crawlers not to fetch; the existing 44-host smoke corpus is unchanged.

### 8.49 Toph (toph.co)

- **URLs and identity (SI-53.01):** token `toph`; exact host `toph.co`.
  Input `www.toph.co` normalizes to the apex and is never requested. HTTP
  upgrades to HTTPS. `/p/<slug>` (optional trailing slash) and
  `/p/<slug>.html` share identity `toph:<slug>`, key `toph-<slug>` and
  canonical URL `https://toph.co/p/<slug>`. Slugs match
  `[a-z0-9]+(-[a-z0-9]+)*`, at most 59 bytes; the key is at most 64 bytes.
  Ignore queries including `statement` language selection. Site/flat layouts
  are `problems/toph/<slug>` and `problems/toph-<slug>`.
  `/c/<slug>` and `/problems/contests/<slug>` select the contest namespace
  identity `toph:<slug>` and canonical list URL
  `https://toph.co/problems/contests/<slug>`; corresponding contest layouts
  use `contests/`. Every other path gives `unsupported{url}` before HTTP,
  including robots-disallowed `/_`, `/api`, `/arena`, `/authorize`,
  `/contests/training`, `/login/`, `/s/`, `/search` and `/settings`.
- **Transport (SI-53.02):** one logical GET of the canonical problem or list
  URL, UTF-8 only; shared dispatcher, 2 s spacing, concurrency 1, permit,
  cache/offline, budgets, status table and §3.2 redirects. Redirect into
  `/login/` gives `auth_required`; another problem gives
  `unrecognized{redirect}`. HTTP 404 gives `not_found`. Shared challenge
  markers apply. The real not-found document has title
  `Page Not Found | Toph`, a `404 Not Found` heading and no `.pview`.
  Saved HTML is supported. Submit displays the canonical problem URL.
- **Problem metadata (SI-53.03):** require `.pview`, otherwise
  `unrecognized{markers}` (except the marked not-found page). Collapse the
  single `h1` within `.artifact__caption`; absent, empty, ambiguous or over
  1024 bytes gives unavailable title plus `title_unparsed`. Collapse
  `.pview__limit` chips: `CPU <t>s` or `CPU <t> s`, decimal seconds to ms;
  `Memory <m> MB` or `Memory <m>MB`, also GB and KB, scaled by 2^20,
  2^30 and 2^10 respectively. Missing/malformed fields independently give
  `limits_unparsed{time_ms}` or `limits_unparsed{memory_bytes}`. Ignore
  per-language `#mdlFactors`.
- **Statement and samples (SI-53.04):** the shared HTML5 parser recovers
  unclosed paragraphs in sections with `.pview__sectionhead` headings
  (Input, Output, Example/Examples). Scan statement prose with each KaTeX
  `annotation[encoding="application/x-tex"]` once, dropping rendered math;
  apply shared English tolerance/multiple-answer tables. Standard I/O,
  batch unless the English interactive phrase appears; then skip samples
  with `interactive_samples_skipped`. Each `.pview__sample`, in order,
  contains `pre#preSample<N>Input` and `pre#preSample<N>Output` with matching
  N; missing/duplicate/mismatched sides give `parser_failure{pairing}`.
  Use §7 bytes; ignore `.pview__samplenotes`. No sample gives `no_samples`;
  more than 64 gives `parser_failure{too_many_samples}`.
- **Contest enumeration (SI-53.05):** GET only the canonical list, since the
  `/c/` page itself lists no tasks. Each task link `a.plist__name` has
  collapsed text `<L>. <title>` (line breaks allowed), label `[A-Z]{1,3}`,
  href `/p/<slug>` and identity `toph:<slug>`. Bad label/member/duplicate
  gives `parser_failure{label|member|duplicate}`. An anchor href containing
  `start=` that is not the current page (`aria-current="page"`, which real
  single-page lists always carry) fails `parser_failure{too_many}`; never
  publish partial lists or emit a new warning token. Missing/empty table is
  a valid empty contest. Collapse the page `h1` and strip a leading
  `Problems from ` (the real heading); unavailable title gives
  `title_unparsed`.
  Shared §8.6 `--only`, 50-member bound, budgets, refetch/offline apply.
- **Fixtures and delivery (SI-53.06):** four real hand-saved problems, a
  404 and the contest list (2026-12-26) remain private and are unnecessary
  for building/testing. Public `tests/fixtures/sites/toph/` has only
  synthetic edge fixtures, regenerated by `scripts/toph_fixtures.py` with
  explicit UTF-8 text I/O and `-text` attributes. Private harness covers
  44 adapters. Toph is excluded from unattended live smoke: its robots.txt
  asks AI crawlers not to fetch. The smoke corpus is unchanged.

### 8.50 MCPT (mcpt.ca, Mackenzie Competitive Programming Team)

Registration of the shared DMOJ fork profile, not a new parser. The four real
hand-saved problems and one not-found page (2026-12-26) follow every rule of
§8.11 and §8.34. Those rules and the behaviour of both existing instances stay
unchanged.

- **URLs and identity (SI-54.01):** token `mcpt`, exact wire host `mcpt.ca`.
  Also accept `www.mcpt.ca` as input, never request it. HTTP becomes HTTPS;
  one trailing slash, query and fragment are ignored. Only `/problem/<code>`
  resolves, code `[a-z0-9]{1,32}` exactly as written. Observed real codes have
  9–16 lowercase letters and digits. Identity `mcpt:<code>`, key
  `mcpt-<code>` (at most 37 bytes, within 64), site location
  `problems/mcpt/<code>`, flat location `problems/mcpt-<code>`. The canonical
  URL and one logical GET are `https://mcpt.ca/problem/<code>`. Submit only
  displays `https://mcpt.ca/problem/<code>/submit`.
- **Refused forms (SI-54.02):** `/contest/<key>` and descendants give
  `unsupported{contest_no_parser}` because contest tables have no labels.
  Every other path refused by DMOJ, including submit, PDF, editorial, rank,
  lists, users, submissions and API paths, gives `unsupported{url}` before
  requests. Empty, uppercase, punctuation and overlong codes are refused.
- **Transport (SI-54.03):** unchanged §8.11 dispatcher, permits, cache/offline,
  budgets, spacing 2 s, concurrency 1, UTF-8 only. Login prefix
  `/accounts/login` gives `auth_required`; HTTP 404 gives `not_found` (real
  page has `h2` text `No such problem`). Shared Cloudflare markers apply.
  Redirects to another problem give `unrecognized{redirect}`.
- **Statement and samples (SI-54.04):** unchanged fork profile (§8.34): the
  unique `div.content-description` directly under `div#content-left` is the
  statement; comments reuse that class and are ignored for samples and hints.
  Title, limits, kind and hints are stock DMOJ (§8.11), with explicit standard
  I/O. Real samples use `h4` headings `Sample Input <n>` / `Sample Output <n>`
  followed by `pre > code`; the existing fork profile already tries this
  dmoj.ca rule first. The free-text fallback of §8.34 also remains unchanged.
- **Saved identity (SI-54.05):** never derive identity from the page's canonical
  link or `og:url`. Real pages advertise an empty host in both
  (`https:///problem/<code>`). The §8.31 saved-page identity check treats such
  values as absent, before URL parsing can reinterpret the path as a host.
  Valid canonical/OG identities still obey the ordinary mismatch and precedence
  rules; `--from-html` is supported.
- **Fixtures and integration (SI-54.06):** real pages stay in the private cases.
  Public `tests/fixtures/sites/mcpt/` contains only synthetic error/identity
  edge cases: reused comment class, empty-host canonical metadata, 404, login
  redirect, contests and unsupported paths/codes. `scripts/mcpt_fixtures.py`
  writes text as UTF-8; fixture checks read UTF-8 and bytes have `-text` attributes. Shared
  storage covers status/fsck, both layouts and migration. Private harness:
  44 adapters; TLS SAN and fixture intercept host: `mcpt.ca` only. MCPT is
  excluded from unattended CI live smoke because its robots.txt asks AI
  crawlers not to fetch. The smoke corpus remains 44 wire hosts and 56/58
  requests for one/two Library Checker examples, in three-week groups each
  reserving at most 24 requests.

### 8.51 MatCom Online Grader (matcomgrader.com)

- **URLs and identity (SI-55.01):** token `matcom`, exact wire host
  `matcomgrader.com`. Accept input `www.matcomgrader.com` without requesting
  it; HTTP becomes HTTPS. Problem input `/problem/<id>/<slug>/` permits an
  omitted trailing slash. ID grammar `[1-9][0-9]{0,6}`, slug grammar
  `[a-z0-9]+(-[a-z0-9]+)*`. Identity is `matcom:<id>`, key `matcom-<id>`,
  site location `problems/matcom/<id>`, flat `problems/matcom-<id>`.
  Slugs do not affect identity. The canonical URL and logical GET are
  `https://matcomgrader.com/problem/<id>/<slug>/`, retaining the input slug
  in `problem.toml`; a key/identity refetch reuses it. A changed slug is a
  metadata update. `/problem/<id>/` input and a bare identity without a
  stored URL use slug `problem`: observed 2026-12-26, a GET without a slug
  answers 404, while any slug serves the page. Queries/fragments are dropped.
  Display-only submit URL: `https://matcomgrader.com/submit/<id>/`.
- **Access (SI-55.02):** one UTF-8 HTML page through the shared dispatcher,
  permits, cache/offline, caps and budgets. Courtesy 2 s, concurrency 1.
  HTTP 404 (including the bare `Not Found` stub) is `not_found`; the shared
  challenge table applies. Redirects to `/accounts/login` or `/login` are
  `auth_required` before following; another problem ID is
  `unrecognized{redirect}`; same-ID slug changes follow §3.2. Unsupported
  paths, including `/submit/…`, `/contests/`, users and status, fail
  `unsupported{url}` before any request. Saved HTML (§8.31) is supported.
- **Recognition and metadata (SI-55.03):** exactly one `div#body` and one
  `div#tests`, else `unrecognized{markers}`. Collapse `h3.title` in the main
  content; strip only a leading `[A-Z]{1,3} - `, then empty or over 1024
  bytes yields `title_unparsed`. Kind is `batch`, I/O is standard.
  In the `h5` starting `Time & Memory limits`, read the
  `a[data-toggle="tooltip"]` title attribute after entity decoding. Split
  literal `<br>` lines; select the first label starting `g++`, else the
  first line. Selected syntax is `<label> (<decimal> s, <int> MiB)`, the
  limits being the last parenthesised group (real labels hold their own,
  `g++ (GCC) 13.2.0 (2 s, 1024 MiB)`);
  accept `MB` too, checked ×1000 to whole ms and ×2^20 bytes. A malformed
  selected field gives `limits_unparsed{time_ms}` or
  `limits_unparsed{memory_bytes}`. No tooltip or empty title means both
  unavailable without warnings.
- **Statement and samples (SI-55.04):** hint text comes from `div#body`,
  `div#input`, `div#output` and optional `div#hints`. Retain `script` TeX
  whose type starts `math/tex`; drop rendered `span.MathJax_Preview` and
  `span.MathJax`, then apply the shared English tolerance/multiple-answer
  tables. Inside `div#tests`, visit `div.sample-test` in order. Each has
  exactly one `div.input` and one `div.output`, each with one `div.pre`
  containing one `span.text`; otherwise `parser_failure{pairing}`. Extract
  only that span using §7, including final LF. Copy-button `onclick` is
  ignored, and `overflow-message` is decoration. No blocks gives zero
  samples and `no_samples`; over 64 gives `parser_failure{too_many_samples}`.
- **Contests (SI-55.05):** `/contest/problems/<cid>`,
  `/contest/overview/<cid>` and `/contest/standing/<cid>` resolve to contest
  identity `matcom:<cid>` in the contest namespace, grammar as for problem
  IDs. GET `https://matcomgrader.com/contest/problems/<cid>` once. Use the
  unique table with `thead` columns `(empty), Problem, Solved, Submit`;
  zero/several means `unrecognized{markers}`. Each direct `tbody` row has
  a `th` link with label `[A-Z]{1,3}`, otherwise `parser_failure{label}`,
  and the Problem `td` link `/problem/<id>/<slug>/`, otherwise
  `parser_failure{member}` (including foreign links). Preserve table order,
  identity by ID and the listed slug in each URL. Duplicate labels or IDs
  give `parser_failure{duplicate}`; over 10 000 gives
  `parser_failure{too_many}`. Empty tables are valid. Collapse contest
  title `h3 > a[href="/contest/problems/<cid>"]` in the side panel;
  absent/empty/overlong title gives `title_unparsed`. Shared §8.6 `--only`,
  50-member selection bound, invocation budgets, refetch and offline apply.
- **Fixtures and workflow (SI-55.06):** the three real problem pages and
  real contest list hand-saved on 2026-12-26 remain private. Public
  `tests/fixtures/sites/matcom/` contains only synthetic edge cases from
  `scripts/matcom_fixtures.py`, with explicit UTF-8 text reads/writes. The
  same harness/private packager, TLS SAN, CLI lists, guide, layout,
  fsck/status and saved-page path apply; the harness covers 45 adapters.
  MatCom is absent from the unchanged live smoke corpus: robots.txt asks
  AI crawlers not to fetch and smoke runs unattended in CI.

## 9. Fixtures

### 9.1 Tiers

| Tier | Where | Content | Runs |
|---|---|---|---|
| synthetic | public repo, `tests/fixtures/sites/<adapter>/<case>/` | written from scratch: minimal markup with the marker structure, no site text | every CI job |
| private excerpts | private notes repo, delivered as an encrypted bundle (§9.3) | reviewed minimal excerpts of real pages: markup skeleton and sample blocks, prose replaced by a placeholder, ≤ 64 KiB each (full contest-list bodies use the response caps in §9.2), one provenance file per case (source URL, retrieval date, what was stripped, review date) | site-fixture job (§9.4) |
| live smoke | the sites, scheduled | real requests | advisory workflow (§10.10) |

### 9.2 Case format and replay transport

- A case directory holds `case.toml` and its body files:
  - `adapter`, `input` (the URL given to `resolve`), `selection`
    (`problem` | `contest` | `section` | `contest_list`);
  - `[[exchange]]` in expected order: `url`, `conditional` (bool),
    `status`, `headers` (array of `[name, value]`), `body` (relative file path),
    `body_encoding` (`identity` | `gzip` | `br`, applied by the harness);
    LibreOJ exchanges additionally carry `method = "POST"` and `request_body`
    (the exact UTF-8 request string); absent fields mean GET and no body.
    Szkopuł exchanges carry `request_language = "pl"` or `"en"`;
    absence means no Accept-Language header;
  - `[expect]`: either `failure = "<class>"` with optional `reason`, or the
    parsed result (`identity`, `url`, `title`, `kind`, `limits`, the
    availability of each, `warnings`, and per pair `input_sha256`,
    `answer_sha256`, `input_len`, `answer_len`; synthetic cases may give
    the bytes inline instead).
- For `selection = "contest_list"`, `adapter` and `input` are the same
  `cpf contests` site token (`codeforces` or `atcoder`), bypassing the problem
  URL resolver. `gym` is an optional Codeforces boolean (default false);
  `archive` is an optional AtCoder boolean (default false); true fetches
  `https://atcoder.jp/contests/archive?page=1`. Each case requires a UTC
  `now`, for example `now = "2026-12-28T00:00:00Z"`. The current parsers
  derive phases from Codeforces response fields and AtCoder table sections,
  without consulting the wall clock.
  - Success expectations may give `count` (total entries), `fetchable`
    (entries with `fetchable = true`), `phases` (optional counts under
    `running`, `upcoming`, `ended`), and `entries` (an array of inline tables).
    Each listed entry requires `identity` and may assert `title`, `phase`,
    `start` (UTC timestamp), `duration_seconds`, `fetchable`, and `url`.
    Entries are matched by identity, regardless of response order; a missing
    identity fails. Omitted fields and phase keys are not checked.
    Unknown expectation, phase and entry keys are errors.
  - Errors use `failure = "<class>"` with optional `reason`; the spelling
    `error = "<class>"` is also accepted for contest lists. Error and success
    expectations cannot be mixed.
  - Body files may be `.json` or `.html`, using the relative path grammar
    and length bound of §9.3. Referenced contest-list bodies may exceed the
    usual 64 KiB excerpt limit, up to 16 MiB for Codeforces or 8 MiB for
    AtCoder (the production decoded response caps); the 64 MiB total corpus
    bound is unchanged. Metadata files retain the 64 KiB bound.
    The listing uses the same `ContestSource` download/parser as
    `cpf contests`, including dispatcher budgets and
    response policy. The Python build/lock, validate and run paths validate
    the case selection, listing expectations and referenced body paths.
- The **replay transport** (feature `http-test-hooks`) replaces only the
  client call of §2.2: the dispatcher, permit (in a temporary permit
  directory with the test time scale), caps and decoders run as in
  production. A request that is not the next expected exchange fails the
  test, including any method, request-body or fixed-language mismatch; POST also requires
  the exact JSON Content-Type. At the end the number of wire requests equals the number of
  exchanges.

### 9.3 Private bundle

- **Plaintext**: a deterministic POSIX ustar archive (entries sorted, mtime
  0, uid and gid 0, mode 0644, regular files only, no pax or GNU
  extension headers) of `manifest.toml` and the case directories. Bounds:
  ≤ 4096 entries, ≤ 64 MiB in total, each path ≤ 100 bytes of
  `[A-Za-z0-9._/-]`, relative, without `.` or `..` components.
- **Manifest** `manifest.toml`: `schema = 1`, `version` (`YYYY-MM-DD.N`),
  `cases` (number of `case.toml` files), `[[file]]` `path` and `sha256`
  for every other member of the archive.
- **Encryption**: `age` to the one hybrid post-quantum `age1pq1…`
  recipient (ML-KEM-768 + X25519), committed as one line in
  `tests/fixtures/site-fixtures.recipient`. Encryption and decryption use
  age ≥ 1.3.0: pin `filippo.io/age` v1.3.0, installed with
  `go install filippo.io/age/cmd/...@v1.3.0` after the pinned
  `actions/setup-go` action (pinned like the other actions). The age
  identity (private key), Actions secret `CPF_SITE_FIXTURES_KEY`, is the
  only stored decryption secret. The separate read-only checkout token
  described below is never used by the test workflow.
- **Hosting**: the ciphertext is an asset `site-fixtures-<version>.tar.age`
  of a **published prerelease** of the public repository, in a release that
  is not immutable, so the asset can be replaced or deleted. It is public
  ciphertext and is downloaded anonymously. No third-party bytes enter git
  history. Deleting an asset does not retract copies already downloaded;
  the protection is the key.
- **Publishing and deletion** happen only in the separate trusted
  `.github/workflows/site-fixtures-publish.yml` workflow (`workflow_dispatch`
  only; inputs `version` (`YYYY-MM-DD.N`) and `action` (`publish` | `delete`)),
  guarded to actors with admin/maintain permission (API permission check or
  `github.actor == github.repository_owner`). Apart from the tag-triggered
  `draft-release` job of `release.yml`, which creates draft releases of
  `cpf` only, it is the only workflow with `contents: write`; the test
  workflow never writes releases. For `publish`,
  it checks out `jcg9129/cpforge-notes` with the second Actions secret
  `CPF_NOTES_READ_TOKEN` (fine-grained, Contents read-only, used only in that
  checkout step, `persist-credentials: false`). From `site-fixtures/` it
  builds the deterministic ustar and `manifest.toml` above: cases are
  `<adapter>/<case>/`, with `case.toml`, body files and `provenance.toml`;
  skip `tools/`, `README.md` and `manifest-notes.md`. It encrypts to the
  committed recipient and uploads `site-fixtures-<version>.tar.age` to the
  published, non-immutable prerelease (create it if missing; tag
  `site-fixtures`). It prints only the lock values `version`,
  `bundle_sha256`, `plaintext_sha256`, `cases` for a reviewed commit updating
  `tests/fixtures/site-fixtures.lock`, never plaintext. `delete` removes that
  version's asset. Plaintext lives only under a fresh mode-0700
  `$RUNNER_TEMP` directory that is always deleted, also on failure.
- **Key rotation**: a new identity and recipient, a new asset encrypted to
  it, the lock updated, the old asset deleted.
- **Version binding**: the tracked lock file
  `tests/fixtures/site-fixtures.lock` (TOML: `schema = 1`, `version`,
  `bundle_sha256` of the ciphertext, `plaintext_sha256` of the archive,
  `cases`) pins the reviewed version. Both hashes are checked (§9.4).
  Updating the corpus is a reviewed public commit that changes only this
  file and the tests that need it.

### 9.4 Delivery in CI

The `site-fixtures` job of `ci.yml` (Linux) runs on `push` to `g2/**`,
`pull_request` and `workflow_dispatch` (never on pushes to `main` or tags;
never `pull_request_target`, never on code from a fork with the secret),
from the change that introduces it on. Job permissions:
`contents: read` only; `actions/checkout` with `persist-credentials:
false`.

1. **Fork PR** (`pull_request` whose head repository is not this
   repository): print exactly `private fixtures skipped: fork PR` and
   succeed, without reading the secret or downloading the asset. This is
   the only skip; every other event and branch requires the corpus.
2. Secret empty or absent → fail (`private fixture key missing`).
3. Download the asset named by the lock anonymously (no token). Its
   SHA-256 ≠ `bundle_sha256` → fail (`fixture bundle does not match lock`).
4. Decrypt into memory or a file under a fresh `$RUNNER_TEMP` directory
   (mode 0700); the key is passed only to this step's environment. Error →
   fail. Archive SHA-256 ≠ `plaintext_sha256` → fail.
5. **Validate before writing anything**: a reader walks every header of the
   archive and refuses (fail, nothing extracted) on any member that is not
   a regular file, any extension header, a path outside §9.3's grammar, a
   duplicate path, a **prefix conflict** (a member path that equals a
   directory component prefix of another member, such as `a` and `a/b`, in
   either order), any of these after ASCII case folding, more than 4096
   members or 64 MiB, or a member set different from `manifest.toml` + the
   manifest's files + the `case.toml` files; it checks every member's
   SHA-256 against the manifest and `version` and `cases` against the lock.
6. **Extract** only after step 5 passed, by the same checked-in reader,
   each member created with exclusive creation (`create_new`, no link
   following) under the fresh directory.
7. Run the ignored test `sites_private` (`--include-ignored`, feature
   `http-test-hooks`) with `CPF_PRIVATE_SITE_FIXTURES` (the directory) and
   `CPF_PRIVATE_SITE_COUNT` (a count file). Without the directory variable
   the test fails. It runs every case through §9.2 and, after the last case
   passed, writes `executed = <n>`.
8. Count file missing or `n ≠ cases` → fail (`executed <n> of <cases>
   private cases`).
9. Always (also after a failure): delete the plaintext directory. No
   artifact upload of anything under it.

- **No plaintext in logs**, on success and on every failure path: the
  reader and the harness print case ids, classes, lengths, SHA-256 values
  and the first differing offset, never page or sample bytes; assertions
  on bytes compare hashes.
- Writers of this repository can change the workflow and so read the key;
  they are trusted. Fork code never runs with it.

## 10. Tests

Integration tests drive the dispatcher or the real `cpf` binary built with
`http-test-hooks`, against the in-tree local server (a tokio listener with
TLS from a test CA, named site hosts mapped to it by the client's resolve
override, ALPN `http/1.1`) or the replay transport. No test except §10.10
touches the network. **Time scale**: integration tests run with the hook's
scale 1/10 (spacing 200 ms and 100 ms, connect 1 s, attempt 3 s; every
other duration of §3.4, §4 and §5, thresholds, caps and `Retry-After`
values included, scaled alike; the request count budget is not scaled)
unless a row says *production*; unit tests assert the
unscaled constants. Binary replay uses scale 1/100 for permit waits,
cooldowns and backoffs, but keeps the invocation budget at scale 1/10
(90 s): durable cache and problem transactions between requests also
consume that deadline. Its attempt deadline is the invocation deadline;
cancellation and the request-count budget remain active. Incomplete
binary replays report the underlying fetch exit/failure and elapsed time
alongside the next unconsumed exchange. **Allowances**: arrival gaps
≥ scaled spacing − 20 ms;
time bounds + 200 ms (×2 on macOS and Windows runners). Platforms: L M W
unless stated.

### 10.1 Client

- `SI-1.01` The `cargo tree` checks of §2.1 pass on the locked graph; MSRV 1.85
  builds for Linux, macOS and Windows targets.
- `SI-1.02` HTTPS to the local server with the test root: 1 request, `200`, body
  intact. Without the test root: `network{tls}`, 1 TLS handshake, 0 HTTP
  requests, no retry.
- `SI-1.03` An HTTPS adapter's `http://` URL handed to the dispatcher directly: refused, 0
  connections.
- `SI-1.04` An h2-only server (ALPN `h2` only): `network{tls}`, exactly 1 connection
  attempt observed by the server.
- `SI-1.05` A sent request has exactly the headers of §3.1 (server records them);
  no `Authorization`, `Proxy-Authorization` or `Cookie`, also after the
  server sent `Set-Cookie`.
- `SI-1.06` **Credentials**: a task URL with userinfo → `unsupported{userinfo}`, 0
  connections; a redirect to `https://u:p@<same host>/…` →
  `network{redirect_userinfo}`, 1 request; `HTTPS_PROXY=http://u:p@<test
  proxy>` (and each other proxy variable, an empty password included) →
  `network{proxy_credentials}`, 0 connections at the proxy and the origin;
  a proxy variable without userinfo → the test proxy records one
  `CONNECT` without `Proxy-Authorization` and the origin one request
  without `Authorization`.
- `SI-1.07` **Connection attempts**: a host name resolving to two addresses, the first
  refusing → 1 connection attempt (one connector call) and 1 wire request in the transport log,
  permit and budget count 1.

### 10.2 Dispatcher

| Id | Server script | Expected (server-counted wire requests, result) |
|---|---|---|
| SI-2.01 | 5 same-host redirects, then `200` | 6, success, `final_url` = last target |
| SI-2.02 | 6 same-host redirects | 6, `network{too_many_redirects}` |
| SI-2.03 | redirect to another host | 1, `network{redirect_offsite}`; 0 at the other host |
| SI-2.04 | redirect to `http://` same host | 1, `network{redirect_offsite}` |
| SI-2.05 | redirect to the login path | 1, `auth_required` |
| SI-2.06 | task A redirected to task B of the same host (both adapters) | 1, `unrecognized{redirect}`; B never requested; through `cpf fetch` nothing published |
| SI-2.07 | AtCoder task redirected to the same task under another contest | 2, success, identity unchanged |
| SI-2.08 | redirect without `Location` | 1, `network{protocol}` |
| SI-2.09 | connection closed after reading the request, 3 times | 3 (no hidden client replay), `network{transport}` |
| SI-2.10 | `Content-Length` 8 MiB + 1 | 1, `network{too_large_wire}`, ≤ 64 KiB of body read |
| SI-2.11 | chunked identity body of 8 MiB + 1 | 1, `network{too_large_wire}` |
| SI-2.12 | exactly 8 MiB identity body | 1, success, `body_len` = 8 388 608 |
| SI-2.13 | gzip of empty members, 8 MiB + 1 on the wire, decodes to 0 bytes | 1, `network{too_large_wire}` |
| SI-2.14 | gzip bomb: ≤ 64 KiB wire, decodes to 8 MiB + 1 | 1, `network{too_large_decoded}`; decoder output stops at 8 388 609 bytes; counting-allocator peak ≤ 8 MiB + 256 KiB above the baseline |
| SI-2.15 | gzip decoding to exactly 8 MiB | 1, success, body equal to the original, allocator peak as above |
| SI-2.16 | gzip member with `FEXTRA` of 65 535 bytes, `FNAME` and `FCOMMENT` of 1024 bytes each, `FHCRC` | 1, success; allocator peak ≤ 8 MiB + 256 KiB above the baseline, and ≤ 256 KiB above it for a 1-byte body |
| SI-2.17 | `FNAME` of 1025 bytes; `FCOMMENT` of 1025 bytes; wrong `FHCRC`; reserved flag set; method ≠ 8; bad `ISIZE`; bad CRC-32 | 1 each, `network{bad_encoding}` |
| SI-2.18 | 100 000 empty gzip members (≈ 2 MiB wire), then a page member | 1, success; allocator peak as above |
| SI-2.19 | stream of `FEXTRA` bytes dripped past the attempt deadline (no output produced) | `network{timeout}` within the deadline + one step + allowance |
| SI-2.20 | `Content-Encoding: br`; `deflate`; `gzip, gzip`; corrupt gzip CRC | 1 each, `network{bad_encoding}` |
| SI-2.21 | body dripped below the attempt timeout | 3, `network{timeout}`, elapsed ≈ 3 attempts + 2 backoffs |
| SI-2.22 | accept, read the request, never answer | 3, `network{timeout}` |
| SI-2.23 | TCP handshake never completes (blackhole hook) | 3 connection attempts, 0 requests, `network{timeout}` after 3 connect timeouts + 2 backoffs |
| SI-2.24 | budget: 50 section members, each answered by 1 redirect then `502` | exactly 200 requests (enumeration included), the remaining members `network{budget}` |
| SI-2.25 | time budget (hook: `D` = 3 s) against `502` | no request starts at or after `D`; the command ends by `D` + allowance; `network{budget}` |
| SI-2.26 | time budget with lock contention: another process holds the permit until `D` + 1 s | the waiter gives up at `D` + allowance with `network{budget}`, 0 requests from it |

### 10.3 Permit and cooldown

Barriers (`http-test-hooks`): `http.after_reserve` (step 6 written, nothing
sent), `http.before_send` (after the reservation, before the request is
written; a test may hold it), `http.after_headers` (headers received,
before their write), `http.after_header_write`, `http.after_classify`
(body classified, before step 8), `http.after_outcome_write` (step 8
written, lock held), `http.before_header_write`, `http.before_outcome_write`
(a test may hold them to delay a write). The hook records the instants
`t_start`, `t_send`, `t_headers`, `t_end` and the write times `t_wh`,
`t_wo` of each attempt (wall clock, ms). State assertions read `<h>.next`
at a barrier or after the command, and compare with the expiry formula of
§4.2 evaluated on the recorded instants, exactly (ms).

- `SI-3.01` **Two processes**, each issuing 10 logical requests to the same host
  (some answered by a redirect, some by one `502`): the server counts
  exactly the expected wire requests (hops and retries included); every
  arrival is ≥ spacing after the previous response ended; no two requests
  overlap. One run at *production* spacing for each host (2 requests per
  process).
- `SI-3.02` **Delayed send**: A held at `http.before_send` for 5 s (scaled) after its
  reservation, then completes; B's next arrival is ≥ A's `t_end` + spacing.
  A held there past `t_start + 30 s` (scaled) → no request is written,
  `network{timeout}`, the server counts 0 from that attempt. A held there
  for 29 s (scaled) and killed → B refuses until A's `t_start + 90 s`,
  which is ≥ the kill time + 60 s.
- `SI-3.03` **Kill after reservation**: A killed at `http.after_reserve`, or at
  `http.after_headers` (the accepted residual of §4.2): the server counts ≤ 1
  from A; B refuses
  `rate_limited` with `retry_at` = A's `pending.since` + 90 s (scaled), 0
  requests; B's written state has no `pending`. Then the server answers
  B's request after that time with `429 Retry-After: 600` (scaled): B
  persists `t_headers + 600 s` and a third process refuses until then (at
  most one extra request).
- `SI-3.04` **Kill after the header write**: `429 Retry-After: 120` (scaled), A
  killed at `http.after_header_write` → B refuses with `retry_at` =
  `max(t_headers + 120 s, t_start + 90 s)` (scaled). The same with
  `Retry-After: 3600`: B refuses until `t_headers + 1 h`.
- `SI-3.05` **Header write validity**: at every `http.after_header_write` (a `200`
  without cooldown received 5 s (scaled) after a reservation whose `next`
  was `t_start + s`; a `429 Retry-After: 3600`) the state satisfies §4.1:
  `written_at = t_wh ≥ t_headers`, `written_at ≤ next`, `pending.since =
  t_start ≤ written_at`, `next ≤ written_at + 1 h + 92 s`; for the `200`
  `next = t_wh + s`, for the `429` `next = max(t_headers + 1 h, t_wh + s)`.
- `SI-3.06` **Delayed writes**: the header write held at `http.before_header_write`
  for 1 s (scaled) → `written_at = t_wh = t_headers + 1 s` (± allowance)
  and `next = max(E_h, t_wh + s)`; the outcome write held at
  `http.before_outcome_write` for 1 s → `next = max(…, t_wo + s)` with
  `t_wo ≥ t_end + 1 s`, and B's next arrival is ≥ `t_wo + s`.
- `SI-3.07` **Body challenge**: a `200` whose body carries the challenge markers →
  at `http.after_outcome_write`, `next = max(t_end + 60 s, t_wo + s)`
  (scaled), class `challenge`; killed at `http.after_classify` → B applies
  `t_start + 90 s`.
- `SI-3.08` **Header cooldown independent of the body**: `429 Retry-After: 30` with a
  corrupt gzip body: at each `http.after_header_write`, `next ≥ t_headers +
  30 s`; the final state equals §4.2 step 8 on the last attempt; class
  `rate_limited`.
- `SI-3.09` **Monotonic**: a unit test of the step-8 merge over generated values
  (`next` never decreases except by the rollback rule); and the legitimate
  transition `429 Retry-After: 120` refused → after the wait, a `503
  Retry-After: 5`: the second write's `next` = `max` of the first state and
  the second's terms, never below the first.
- `SI-3.10` **Header write failure with a known cooldown**: `429 Retry-After: 3600`
  and every rename into the permit directory made to fail from
  `http.after_headers` on → `rate_limited`, 3 write tries, the command
  reports `cooldown_not_persisted{host, retry_at = t_headers + 1 h}`, every
  later wire request of the invocation to that host `network{permit}` with
  0 requests and no further write attempt; after the command the state on
  disk is byte-identical to the reservation write (`pending = request`,
  `since = t_start`). The next process (renames working again) refuses
  until `t_start + 90 s`, then sends exactly one request, which receives
  `429 Retry-After: 3600` and persists `t_headers' + 1 h`; a third process
  refuses until then (the accepted residual: one extra request).
- `SI-3.11` **Reservation write failure**: renames failing before step 6 → 0
  requests, `network{permit}`.
- `SI-3.12` **Outcome write failure** without a cooldown (`200`, renames failing at
  `http.after_classify`): success for this request, later requests to the
  host in the invocation `network{permit}`, the next process applies
  `t_start + 90 s`. A failed directory sync after a successful rename
  (injection hook) → warning only, the new state is in effect.
- `SI-3.13` **Cancellation**: during the attempt after `t_headers` (`429
  Retry-After: 30`) → state `max(t_headers + 30 s, t_wo + s)`, no
  `pending`; before `t_headers` (headers delayed 5 s) → state `t_start +
  90 s` (scaled), no `pending`; in each case the cancellation status.
- `SI-3.14` **Lock failure**: `<h>.lock` is a directory, or the permit directory is
  read-only: `network{permit}`, 0 requests. Unreadable state: same.
  Malformed state, and a state outside its validity rule (`next =
  written_at + 3 h`): refused with `retry_at` = read time + 90 s (scaled);
  the file read back after the refusal is valid and holds exactly that
  `next`. `too_new` state: `network{permit_state}`, file unchanged.
- `SI-3.15` **Filesystem**: each refused type of §4.4 through the filesystem-type
  injection hook → `network{permit_fs}`, 0 requests; the CI filesystem
  (ext4 or tmpfs, APFS, NTFS) is accepted.
- `SI-3.16` **Clock rollback** (wall-clock injection hook): CSES state `next =
  written_at + 1 h`, clock moved back 3 s → refused, `retry_at` = now + 1 h
  (the full remaining duration as of the write); moved back 2 days → the
  same; moved forward 30 min → `retry_at` = `next`, 30 min nearer.
- `SI-3.17` **Persisted cooldown refusal** (unscaled values, run scaled): state
  `now + 61 s` → `rate_limited` with `retry_at`, 0 requests; `now + 59 s`
  → waits, then exactly 1 request, sent no earlier than the state value.
- `SI-3.18` **Cancellation while waiting** (state `now + 30 s` scaled, cancel after
  1 s): 0 requests; the command ends within 1 s + allowance with the
  cancellation status (6 on Windows and for API cancellation; the
  re-raised signal on Unix, report §5.3).
- `SI-3.19` **Lock busy**: another process holds the lock past 120 s (scaled 12 s):
  `network{permit_busy}`, 0 requests from the waiter.
- `SI-3.20` **Permit directory base**: `CPF_CACHE_DIR` absolute → the permit files
  are created under `$CPF_CACHE_DIR/http/`; unset, with the user-layer
  `http.cache_dir` absolute → under it; both set → `CPF_CACHE_DIR` wins;
  neither → Linux `$XDG_CACHE_HOME/cpforge/http/` when `XDG_CACHE_HOME`
  is absolute and `$HOME/.cache/cpforge/http/` when it is unset, empty or
  relative; macOS `$HOME/Library/Caches/cpforge/http/`; Windows
  `%LOCALAPPDATA%\cpforge\http\`, each on its OS. A relative
  `CPF_CACHE_DIR`; on Linux `HOME` unset with no usable `XDG_CACHE_HOME`;
  on macOS `HOME` unset; on Windows `LOCALAPPDATA` unset → each
  `network{permit}`, 0 connections, no file created. A relative
  `http.cache_dir` is the configuration error of config §11 (exit 7, 0
  connections).

### 10.4 Outcome table

One test per row and step of §5. Each asserts the server-counted wire
requests, the class, and the state after the last attempt, equal (ms) to
`max(listed terms, t_wo + s)` on the recorded `t_headers`, `t_end` and
outcome-write time `t_wo` of that attempt (§4.2 step 8):

| Id | Script | Requests | Class | Expiry terms of the last outcome write (besides `t_wo + s`) |
|---|---|---|---|---|
| SI-4.01 | `502`, `502`, `200` | 3 | success | — (`t_wo + s` only) |
| SI-4.02 | `502` × 3; `504` × 3; `503` (unusable) × 3 | 3 | `network{status}` | `t_end + 8s` |
| SI-4.03 | `503` no `Retry-After`, then `200` | 2 | success, second arrival ≥ first `t_end + 2s` | — (`t_wo + s` only) |
| SI-4.04 | `503` `Retry-After: 5`, then `200` | 2 | success, second arrival ≥ first `t_headers + 5 s` | — (`t_wo + s` only) |
| SI-4.05 | `429` `Retry-After: 5` × 3 | 3 | `rate_limited` | `t_headers + 5 s` |
| SI-4.06 | `429` without `Retry-After` | 1 | `rate_limited` | `t_headers + 60 s` |
| SI-4.07 | `429` `Retry-After: 120`; `503` `Retry-After: 120` | 1 | `rate_limited` | `t_headers + 120 s` |
| SI-4.08 | `429` `Retry-After: 99999` | 1 | `rate_limited` | `t_headers + 1 h` |
| SI-4.09 | `429` with an HTTP-date 30 s after `t_headers` (each of the 3 formats), then `200` | 2 | success | — (`t_wo + s` only) |
| SI-4.10 | `429` with a malformed value, a past date, 11 digits, two fields | 1 each | `rate_limited` | `t_headers + 60 s` |
| SI-4.11 | `503` with each unusable value above, then `200` | 2 | success | — (`t_wo + s` only) |
| SI-4.12 | `403`; `503` with `cf-mitigated: challenge` | 1 each | `challenge` | `t_headers + 60 s` |
| SI-4.13 | `200` whose body has challenge markers; login markers | 1 each | `challenge`; `auth_required` | `t_end + 60 s` |
| SI-4.14 | `503` `Retry-After: 120` with `cf-mitigated: challenge` | 1 | `challenge` | `t_headers + 120 s` |
| SI-4.15 | `429` `Retry-After: 30` with a corrupt gzip body, × 3 | 3 | `rate_limited` | `t_headers + 30 s` |
| SI-4.16 | `401`; `404`; `410`; `407`; `500`; `501`; `204` | 1 each | per §5 step 5 | — (`t_wo + s` only) |
| SI-4.17 | connect refused × 3 | 3 connection attempts, 0 requests | `network{transport}` | `t_end + 8s` |
| SI-4.18 | `200` with a body reset, then `200` | 2 | success | — (`t_wo + s` only) |

(`8s` is `s × 2^3`; the scale applies to every term.)

### 10.5 Cache and offline

- `SI-5.01` `200` with `ETag`: stored; the next online fetch sends `If-None-Match`,
  gets `304`: 1 request, body equal to the stored one, `from_cache =
  true`, `status = 304`.
- `SI-5.02` `Last-Modified` only → `If-Modified-Since`; no validators → an
  unconditional request.
- `SI-5.03` **Through a redirect**: online `A → B → 200` stores the entry under `A`
  with `final_url = B`; the next online fetch sends the conditional
  headers on the request to `B` only (server records them); `--offline`
  for `A` → success, 0 requests, provenance `final_url = B`. An entry for a
  task whose `final_url` resolves to another identity (edited entry) →
  `offline_miss`.
- `SI-5.04` **Transitions from a populated entry**: `200` with `no-store`, `200` with
  `Vary: *`, `404`, a login page → entry file gone, a later `--offline` →
  `offline_miss`; `304` with a new `ETag` → the next request sends the new
  value; `304` with `no-store` → body used, entry gone; `502` × 3 → entry
  unchanged.
- `SI-5.05` Corrupt entries (body byte flipped, truncated header, `schema = 99`):
  unconditional request, entry replaced, fetch succeeds.
- `SI-5.06` `Vary: Accept-Encoding` with a stored value different from the current
  one: unconditional request.
- `SI-5.07` **304 merging** from a populated entry: a `304` with `Content-Type:
  text/html; charset=iso-8859-1` → the stored `content_type` replaced and
  the parse fails `unsupported{charset}`; a `304` with `Vary: Accept` →
  the entry's `Vary` names become `Accept` with the validating request's
  value, and the next request with that value is conditional.
- `SI-5.08` **Failed eviction**: unlink of the entry made to fail during a `no-store`
  transition → a warning naming the entry; a later `--offline` fetch reads
  that entry, with provenance `from_cache = true` and its stored
  `final_url` and `stored_at`.
- `SI-5.09` `--offline` with an entry: 0 requests, 0 permit files touched, result
  equal to the online result; without an entry: `offline_miss`, 0
  requests. `--offline` creating a new problem from a cache entry: the
  published samples equal the online run's bytes.

### 10.6 Canonical bytes

Golden table, each row a synthetic recognized page with one sample `<pre>`
(shown as its source) and the expected bytes:

| Id | Source of the sample element | Bytes |
|---|---|---|
| SI-6.01 | `<pre>1 2\n</pre>` | `1 2\n` |
| SI-6.02 | `<pre>\n1 2\n</pre>` | `1 2\n` |
| SI-6.03 | `<pre>\n\n1\n</pre>` | `\n1\n` |
| SI-6.04 | `<pre>1 2</pre>` | `1 2\n` (appended) |
| SI-6.05 | `<pre>1\n\n</pre>` | `1\n\n` (kept) |
| SI-6.06 | `<pre>a&lt;b&amp;c&#x41;&#66;&nbsp;d</pre>` | `a<b&cAB d\n` |
| SI-6.07 | `<pre>1<br>2<br/>3</pre>` | `1\n2\n3\n` |
| SI-6.08 | source bytes `<pre>1\r\n2\r3</pre>` | `1\n2\n3\n` |
| SI-6.09 | `<pre>1&#13;&#10;2&#13;3</pre>` | `1\n2\n3\n` |
| SI-6.10 | `<pre>1 \n2\t </pre>` | `1 \n2\t \n` (trailing spaces kept) |
| SI-6.11 | `<pre>é</pre>` | `c3 a9 0a` |
| SI-6.12 | raw U+00A0 (`c2 a0`) between `1` and `2` | `1 2\n` |
| SI-6.13 | `<pre></pre>`; `<pre>\n</pre>` | empty (0 bytes) |
| SI-6.14 | `<pre> </pre>` | ` \n` |
| SI-6.15 | `<pre><var>N</var> <span>3</span></pre>` | `N 3\n` |
| SI-6.16 | `<pre>1<!-- c -->2</pre>` | `12\n` |
| SI-6.17 | `<pre>&#0;</pre>` | `ef bf bd 0a` |

- `SI-6.18` Malformed UTF-8 (byte `ff`) outside every sample → `parser_failure{utf8}`,
  nothing published. A UTF-8 BOM → removed, samples unchanged.
- `SI-6.19` `charset=iso-8859-1` header; no header and `<meta charset="windows-1252">`
  → `unsupported{charset}`. Header `utf-8` with that meta → accepted.
- `SI-6.20` Through `cpf fetch`: the published files' bytes equal the table's
  bytes exactly.

### 10.7 AtCoder

`SI-7.01` Synthetic fixtures (public) and private excerpts (§9.3) for: modern task
with English and Japanese sections (samples from the English section
only, N pairs, not 2N); `ja` configured → Japanese section; Japanese-only
old page → `language_fallback` and its samples; ARC and AGC tasks; zero
samples on a recognized page → 0 pairs and `no_samples`; interactive
marker → `kind = "interactive"`, 0 pairs, `interactive_samples_skipped`;
"any valid answer" → `multiple_answers_hint`; tolerance statement →
`tolerance_hint`. Failures: input 3 without output 3 →
`parser_failure{pairing}`; **sample containers**: an output container with
its heading but no `<pre>`, an input container with two `<pre>`, a heading
outside any container, a `<pre>` outside every sample container (orphan),
input 1 and output 1 headings in one container sharing one `<pre>` → each
`parser_failure{pairing}`; duplicate section →
`parser_failure{duplicate_section}`; chosen language without samples while
the other has them → `parser_failure{language_mismatch}`; login page →
`auth_required`; `404` → `not_found`; challenge → `challenge`; contest not
started → `not_available`; each required marker removed in turn →
`unrecognized`; limit values unparseable → limits unavailable,
`limits_unparsed`, samples kept.

`SI-7.02` **Problem-level failures** through `cpf fetch` (a resolved task whose
fetch fails): the tree under `problems/` and `contests/` is unchanged
(listing and bytes hashed), no entry is left in `.cpforge/downloads/`,
`.cpforge/fetch/<p>/status.toml` records `failed` with the class (storage
§5.8.9), no journal or history record exists, and the exit status is the
`site` status.

`SI-7.03` **Selection-level failures** (before any problem transaction, storage
§5.8.1): an unsupported URL → `unsupported`, 0 requests; a URL with
userinfo → `unsupported{userinfo}`, 0 requests; an enumeration page
classified as a failure; a contest of 51 tasks → `selection_too_large{51}`
with exactly 1 enumeration request and 0 member requests counted; an
unknown `--only` label. Each: nothing created under `problems/`,
`contests/`, `.cpforge/fetch/` or `.cpforge/downloads/`.

`SI-7.04` **Adapter-result boundaries** (through `cpf fetch`, against storage
§5.8.1): title of 1024 bytes → written; 1025 bytes → `title`
unavailable, `title_unparsed`, nothing else changed; canonical URL at the
2048-byte bound accepted (the native grammar keeps real URLs far below
it); time limit `1` ms and `2^53` ms accepted, `0` and `2^53 + 1` →
unavailable (`limits_unparsed`); memory `1 KiB` and a value of exactly
`2^53` bytes accepted, `0` and above `2^53` bytes → unavailable; 64 pairs
→ 64 entries, 65 → `parser_failure{too_many_samples}`, nothing published.
**Judging settings preserved**: a page with a tolerance hint, an "any
valid answer" hint and an interactive marker, fetched into a problem
whose `problem.toml` has `[config]` (`compare`, `language`) and `[check]`
tables and whose `contest.toml` record has user keys: those tables and
keys are byte-identical afterwards; only the tool fields of storage §5.8.2
change.

`SI-7.05` **Heuristic contests and other kinds**: the task URL
`/contests/ahc040/tasks/ahc040_a` answered by a page that is otherwise a
recognized batch task → `unsupported{kind}`, 1 request, with the
problem-level failure assertions above; the same page for
`/contests/abc400/tasks/abc400_a` → a batch problem, published; a page
carrying each kind marker of the marker table other than the interactive
one → `unsupported{kind}`, nothing published.

`SI-7.06` **Contest enumeration**: a task table of three rows → members `(A,
atcoder:abc400_a)`, `(B, atcoder:abc400_b)`, `(C, atcoder:abc400_c)` in
table order. Failures, each with exactly 1 request and the selection-level
assertions above: a row label `A*` and a label of 17 characters →
`parser_failure{label}`; a row link `/contests/abc400/submit` and one to
another host → `parser_failure{member}`; two rows labelled `A`, and two
rows linking one task → `parser_failure`; 10 001 rows →
`parser_failure{too_many}`. A table of exactly 10 000 rows is parsed and
then refused by the bulk bound (`selection_too_large{10000}`).

`SI-7.07` **Fetch document and status per class** (through `cpf fetch --json`): one
case per class of §8.3 for a single task (`auth_required` by a login
redirect, `challenge` by `403`, `rate_limited` by `429 Retry-After: 120`,
`not_found`, `not_available`, `unsupported{kind}`, `unrecognized`,
`parser_failure{pairing}`, `network{status}` after three `502`,
`offline_miss`) → exit 12 and `problems[0].failure` with that `class`, its
`reason` where the class carries one, `http_status` of the last response
(`null` without one), `retry_at` only for `rate_limited`, and `provenance`
`null` exactly when no response was obtained; `network` equal to the
server's counts. A URL-level failure (an unsupported URL, a contest
enumeration answered by `404`) → the `error` document with `command:
"fetch"` and class `site`, exit 12. A committed single task, and a contest
of three with the second member failing `not_found`, give documents equal
to the fixtures `fetch.json` and `fetch_contest_partial.json` (exit 0 and
9).

### 10.8 CSES

`SI-8.01` Ordinary task (1 pair); several examples (pairs in order); recognized
task without example → 0 pairs, `no_samples`; interactive → `kind =
"interactive"`, 0 pairs; **example blocks**: an input label without its
`<pre>`, an output label followed by another label, an orphan `<pre>`
inside an example block, two outputs for one input → each
`parser_failure{pairing}`; login redirect → `auth_required`, 1 request;
unknown id: `404` → `not_found`, and a `200` unknown-task document
(synthetic, with the unknown-task markers and none of the required
markers) → `not_found`, nothing published, not `unrecognized`; section enumeration → members in list order,
labels equal native ids, `section` named; task in no section →
`parser_failure{section}`;
`/problemset/view/<n>` and `/problemset/task/<n>/` normalize to the
canonical URL; a redirect from task `<n>` to task `<m>` →
`unrecognized{redirect}`. Bulk: a 51-member section → refused after
exactly 1 request. The problem-level and selection-level assertions of
§10.7 apply to each failing case of its kind.

- `SI-8.02` Contest task: contest breadcrumb, sidebar time and navigation
  coexist with statement `h1` headings; title, limits and samples parse
  once, with identity `cses:510-a` and canonical uppercase task URL.
- `SI-8.03` Contest list: ignore General text/link entries, language form,
  title whitespace and score icons; preserve labels and member order.
  Recognized empty list → zero members; duplicates → `parser_failure`;
  10 001 members → `parser_failure{too_many}`.
- `SI-8.04` Invalid label or label/link mismatch →
  `parser_failure{label}`; foreign-contest or non-task link →
  `parser_failure{member}`.
- `SI-8.05` Login-gated list and task → `auth_required`; ordinary header
  Login link succeeds; unknown contest `404` → `not_found`; unknown
  not-started document → `unrecognized`.
- `SI-8.06` Collections → `unsupported`, zero requests and numbered-contest
  guidance; `/<c>/text/...`, scores/messages/stats/other paths and lowercase
  task label URLs → `unsupported`, zero requests.
- `SI-8.07` Contest bulk 51 members → refused after exactly one request,
  before member requests or writes. `--only` selects exact labels once,
  preserves listing order, permits a subset of a larger listing and
  refuses unknown labels. Cache/offline and refetch use the shared contest
  path, including membership and status/fsck acceptance of new keys.
- `SI-8.08` Task redirect to another task/contest and enumeration redirect
  to another contest → `unrecognized{redirect}`, online and cached.

### 10.9 Private delivery

- `SI-9.01` A same-repo branch run: the job (permissions `contents: read`, checkout
  without persisted credentials) downloads the prerelease asset
  anonymously,
  decrypts it, every check of §9.4 passes, and `executed` equals `cases`
  of the lock and the manifest.
- `SI-9.02` Test workflow without the secret → the job fails at step 2, it does not
  skip.
- `SI-9.03` A ciphertext of another version → fails at step 3; a lock with the
  right ciphertext hash but another `version` → fails at step 5.
- `SI-9.04` One case disabled in the harness → fails at step 8 (`executed n − 1 of
  n`).
- `SI-9.05` **Hostile archives** (unit tests of the reader, synthetic, no secret):
  `../x`, `/x`, a symlink, a hard link, a directory entry, a device, a pax
  header, a GNU long-name header, a duplicate path, `A` and `a`, `a`
  before `a/b`, `a/b` before `a`, `A` and `a/b`, 4097
  members, 64 MiB + 1 in total, an unlisted member, a listed file missing,
  a hash mismatch → each refused at step 5 with **no file created** under
  the target directory (listing empty) and nothing written outside it (a
  sentinel directory beside it unchanged).
- `SI-9.06` A fork PR → the exact skip line, the asset is not downloaded, the secret
  not referenced by any executed step, the job succeeds, every other job
  runs.
- `SI-9.07` A scan of the job log for marker strings planted in the private cases
  finds none, in the passing run and in the runs failing at steps 3, 5 and
  8; the workflow uploads no artifact from `$RUNNER_TEMP`.

### 10.10 Live smoke (advisory)

- `SI-10.01` Workflow `live-smoke.yml`: weekly schedule and manual dispatch,
  concurrency group `live-smoke` (no parallel runs), never a required check.
- `SI-10.02` Select a deterministic subset by the current UTC ISO week:
  adapter indices in the fixed corpus modulo 3 match the week number modulo 3.
  The corpus has AtCoder, CSES, Kattis, yukicoder, DMOJ, Timus, POJ, Algotester 40500, Dotcpp, infoarena, EOJ, Acepta el Reto 100, laptrinhonline.club tichpxmst, HUSC free002, acmp, USACO, QOJ,
  Universal Cup, UOJ, Library Checker, Project Euler, AOJ, LibreOJ, Luogu, Quera,
  Szkopuł Narciarze, Baekjoon A+B, SPOJ TEST, Eolymp No.1, oj.uz APIO14_palindrome, TIOJ 1001, NTUCPC 1001, NTHUOJ 15115, NZOI Training 1040, CodeChef FLOW001, ZeroJudge a001, Informatics 1 and HackerEarth toggle-string, KOI Study No.1, Jutge P10047_en
  (forty-four wire hosts, unchanged by MCPT). MCPT and Toph are excluded:
  their robots.txt asks AI crawlers not to fetch. Every corpus adapter is
  covered in three ordinary consecutive weeks, or at most five across a
  53-week year boundary. Manual runs may supply `--adapters a,b` (also a
  workflow-dispatch input); unknown/empty/duplicate tokens or a selection
  reserving more than 24 requests are refused before fetching.
  Use a fresh workspace and permit directory with `CPF_HTTP_LOG`, one JSON
  line per wire request, including failed requests, redirects and retries;
  never log bodies.
- `SI-10.03` Reserve requests per selected adapter: Library Checker `3+2N`
  (fixed A+B has two example pairs, so 7); QOJ/UOJ/Universal Cup up to 3,
  AOJ 2, Szkopuł up to 2, oj.uz up to 2, Eolymp `1+2N` (fixed No.1 reserves 3), HackerEarth practice 2 (legacy GET + 307 hop), others 1. All three rotation groups reserve ≤ 24.
  Before each invocation, compare its reservation with the remaining budget;
  stop with `request_budget` if insufficient. Set `CPF_HTTP_SMOKE_BUDGET`
  to the remaining count (1–24). The dispatcher applies this additional,
  lower ceiling before every wire request, including hops/retries; invalid
  values fail closed with zero requests. Unset retains the production
  200-request ceiling, which this setting can never raise. This enforces the
  unchanged 24-request bound even if retries or changed live metadata add
  work; `network{budget}` is classified `request_budget` by the smoke script.
  Pass requires every selected problem to be recognized, freshly fetched
  and published with valid sample files (at least one pair, except Project
  Euler: `output_only`, zero pairs and `no_samples`; oj.uz may also have
  zero pairs for a metadata-only problem or a grader package). Per-invocation counts
  must match log deltas; the complete log must contain ≤ 24 records. Stop
  immediately on workflow/log failures, when accounting can no longer be trusted.
- `SI-10.04` A classified failure opens one issue labelled `live-smoke`, or comments
  on the open one (deduplicated by title).

### 10.11 Codeforces

The synthetic corpus is `tests/fixtures/sites/codeforces/`; replay uses the
production dispatcher and cache. Every listed refusal checks that no further
request is made. Successful fixtures also parse again from the offline cache.

| Row | Fixture / check | Expected |
|---|---|---|
| SI-11.01 | ordinary old `<br />`; problemset alias, HTTP, slash/query/fragment | canonical identity/URL, exact `8\n` / `9\n` bytes, 1 request |
| SI-11.02 | several samples within and across blocks, including a pair split across blocks | ordered pairs, ordinals from 1 |
| SI-11.03 | modern adjacent test-example-line divs, nested inline text, br, empty div, data-content | exact bytes, attributes ignored |
| SI-11.04 | interactive by statement and by tag; malformed sample markup | interactive, empty samples, skipped warning |
| SI-11.05 | file input or output; `stdin`/`stdout` values; decimal 0.5/2.5 seconds; nonintegral ms; kilobytes | valid file names recorded on creation; one-sided I/O omits the standard side; invalid path or colliding names refused with file_io; short values are standard I/O; exact limits or warnings |
| SI-11.06 | G1 label; matching, mismatched, missing-space and collapsed title prefixes | exact prefix stripping only |
| SI-11.07 | each required marker missing, including property title | unrecognized, no publication |
| SI-11.08 | input without output, two outputs, missing/two pre elements, 65 pairs | parser_failure{pairing}; 64 accepted |
| SI-11.09 | no samples; sample heading without container or container without heading | no_samples; pairing failures |
| SI-11.10 | title and every CSES Cloudflare marker, 403, challenge header | challenge, 1 request, persisted cooldown |
| SI-11.11 | problem/contest redirect to root; gym attachment; enter redirect | not_found / unsupported{statement_attachment} / auth_required, 1 request |
| SI-11.12 | problemset ↔ contest alias redirects; another problem | followed aliases; unrecognized{redirect} after 1 request |
| SI-11.13 | unsupported paths, labels, number widths, www/mobile/mirror hosts | unsupported, zero requests |
| SI-11.14 | contest title, A/G1 order, foreign href, label mismatch, invalid label, duplicate | ordered members or member/label/duplicate failure |
| SI-11.15 | empty contest, missing title/table, gym contest | empty recognized; title_unparsed / unrecognized; gym identities |
| SI-11.16 | 51 members through CLI, then --only A3 | refuse after exactly 1 request with no publication; 2 requests for selected member |
| SI-11.17 | names grammar; problem/contest flat/site mapping and migration | keys and bindings preserved; malformed natives rejected |
| SI-11.18 | shared replay/CLI fetch, refetch/offline, --only, 50-member and 200-request bounds, status/fsck in both layouts, gym | shared paths accept keys; exact stored samples; no offline requests |
| SI-11.19 | submit URL from validated contest/gym identity, G1 | canonical uppercase label; invalid identities refused |

### 10.12 Kattis

The synthetic corpus is `tests/fixtures/sites/kattis/`, written from scratch.
Replay uses the production dispatcher, permit and cache, checks exact request
counts, and replays every success from the offline cache.

| Row | Fixture / check | Expected |
|---|---|---|
| SI-12.01 | ordinary, HTTP/slash/query/fragment; three samples; canonical bytes | canonical identity/URL, ordered exact pairs, 1 request; ZIP link ignored |
| SI-12.02 | zero samples; Interaction heading with malformed samples; prose/h3 | no_samples; interactive_samples_skipped; batch |
| SI-12.03 | tolerance and multiple-answer phrases | shared hints |
| SI-12.04 | 0.5/1/2.5/5 s; nonintegral ms; MB/GB; missing CPU or memory | exact limits or field-specific limits_unparsed; metadata cards ignored |
| SI-12.05 | each required marker missing or repeated | unrecognized{markers} |
| SI-12.06 | one td, missing/two/extra pre, mismatched/repeated/gapped/zero numbers, extra row, header outside table | parser_failure{pairing} |
| SI-12.07 | 64 and 65 tables | 64 accepted; pairing failure at 65 |
| SI-12.08 | 404; login redirect; challenge title, every shared marker, 403/header; another problem redirect | not_found; auth_required; challenge with cooldown; unrecognized{redirect}; 1 request |
| SI-12.09 | contest lists; files, statistics, lists, submissions/users, foreign hosts, uppercase and invalid ids | contest_no_parser for contest lists; unsupported otherwise; 0 requests |
| SI-12.10 | names grammar, ContestIdentity refusal, layout mapping/inverse | stable keys, exact native grammar, no contests |
| SI-12.11 | CLI replay fetch/cache, status/fsck, both layouts and migrations | exact published input/answer, 1 wire request, 0 offline requests |
| SI-12.12 | submit stage | no URL |

### 10.13 yukicoder

The synthetic corpus is `tests/fixtures/sites/yukicoder/`, written from
scratch. Replay uses the production dispatcher, permit and cache, asserts
exact wire counts and repeats every successful parse offline.

| Row | Fixture / check | Expected |
|---|---|---|
| SI-13.01 | ordinary two samples; HTTP/slash/query/fragment; canonical bytes; data-file and input-format pre | canonical identity/URL, ordered exact pairs, 1 request |
| SI-13.02 | standard, special, reactive and unknown/missing judge labels | batch; multiple_answers_hint; interactive_samples_skipped with no pairs; unsupported{kind} |
| SI-13.03 | decimal 1.500 s, fractional ms, missing memory | 1500 ms or field-specific limits_unparsed |
| SI-13.04 | Japanese tolerance and multiple-answer phrases | shared hints, no repeated special-judge hint |
| SI-13.05 | number mismatch; each required marker missing or repeated | unrecognized{markers} |
| SI-13.06 | missing pre, output before input, numbering gap/repeat, missing blocks, extra pre, interposed element, 65 samples | parser_failure{pairing} |
| SI-13.07 | zero samples; 64 samples; reactive response samples | no_samples; 64 accepted; reactive samples ignored |
| SI-13.08 | unknown-number list (200), 404, /auth redirect, shared challenge markers/status/header, another problem redirect | not_found; auth_required; challenge; unrecognized{redirect}; 1 request |
| SI-13.09 | internal ids, submit paths, lists, submissions/users/wiki/API, other hosts and invalid numbers | unsupported; 0 requests |
| SI-13.10 | contest labels, members and title; malformed label/link/number; duplicate label/member; empty/missing title | ordered membership; label/member/duplicate failures; empty contest; title_unparsed |
| SI-13.11 | 51-member contest; --only including duplicates and reversed order; 50 members | refuse after 1 request with no records; filter before cap and preserve enumeration order; accept 50 |
| SI-13.12 | names grammar, layout mapping and inverse, both migrations | exact problem/contest bounds; stable keys |
| SI-13.13 | CLI replay problem/contest, refetch/cache, offline selection, status/fsck | exact published samples and memberships; 0 offline requests |
| SI-13.14 | contest 10 000 / 10 001; shared invocation budget | accept bound / too_many; exhausted members get budget outcomes |
| SI-13.15 | submit URL | canonical `/problems/no/<n>/submit` from validated identity |

### 10.14 Library Checker

The synthetic corpus is `tests/fixtures/sites/librarychecker/`, written from scratch.

- `SI-14.01`: ordinary two-example fetch, 7 ordered requests on two hosts,
  exact bytes including CR, extra LF and a body without final LF; decimal
  time, missing Content-Type, unavailable memory without warning.
- `SI-14.02`: zero and 65 examples, either missing partner, invalid hashes,
  integrity mismatch and example 404; failures publish nothing.
- `SI-14.03`: API 404 costs one request; malformed JSON, missing member
  and bad version give metadata failures; bucket 403/429/503 use shared rows.
- `SI-14.04`: checker 404, over 1 MiB and invalid UTF-8 warn and commit;
  no checker is configured. Redirects are never followed.
- `SI-14.05`: offline all cached succeeds without requests; one missing
  cache entry gives offline_miss; invocation budget counts 3 + 2N.
- `SI-14.06`: unsupported URLs cost zero requests; name and key bounds,
  both layout directions, status/fsck and the CLI replay path.
- `SI-14.07`: identical checker unchanged, changed upstream replaces
  owned bytes, user edits are kept with checker_kept_edited, and existing
  [check] bytes remain unchanged. Human snippet and JSON checker path match.

### 10.15 DMOJ

The synthetic corpus is `tests/fixtures/sites/dmoj/`, written from scratch
following the open-source templates (§8.11); real-page cases remain pending.
Every successful replay also verifies an offline fetch without wire requests.

| Row | Cases | Expected |
|---|---|---|
| SI-15.01 | ordinary numbered `pre > code`, unnumbered, CCC output wording, three samples | ordered canonical pairs |
| SI-15.02 | h4/h2 and all h1–h6, case/whitespace, explanation ignored, headings outside statement, empty/nested/entity sample text | exact statement scope and §7 bytes |
| SI-15.03 | interactive phrase; tolerance and multiple-answer phrases; PDF-only | interactive skip; hint warnings; no_samples |
| SI-15.04 | 2.0s, 1s, 0.5s; 256M, 1G, 512K, 64M; per-language cards; malformed/fractional/overflow limits | exact main limits or field-specific limits_unparsed |
| SI-15.05 | each title/h2/statement/name/value/time/memory marker missing; duplicate required blocks | unrecognized{markers} |
| SI-15.06 | no pre, input without output, two inputs, output first, unequal/nonsequential numbers, mixed numbering, 64/65 pairs | accept 64; other cases parser_failure{pairing} |
| SI-15.07 | 404, login redirect, challenge title/status/header, redirect to another problem | not_found, auth_required, challenge, unrecognized{redirect}; one request |
| SI-15.08 | contest, PDF, submit, list, submissions, user, API, other hosts, uppercase and invalid codes | unsupported; zero requests |
| SI-15.09 | names grammar bounds, flat/site mapping and inverse, both migrations, status/fsck, submit URL | stable identity/key, canonical submit URL |
| SI-15.10 | CLI end-to-end replay fetch, refetch and offline after both layout migrations | exact published input and answer, one online/zero offline requests |

### 10.16 Timus

The synthetic corpus is `tests/fixtures/sites/timus/`, written from scratch.
Every successful replay also verifies offline parsing without wire requests.

| Row | Cases | Expected |
|---|---|---|
| SI-16.01 | ordinary row, two rows with/without LF, two tables, uppercase served tags, CR/CRLF/entities | ordered exact §7 pairs; one canonical request |
| SI-16.02 | 1.0 second, 0.5 second, 2 seconds, 2.5 seconds, fractional ms, unparsed memory | exact limits or field-specific limits_unparsed |
| SI-16.03 | interactive, tolerance, multiple answers, zero tables | interactive skip, hint warnings, no_samples |
| SI-16.04 | matching/mismatched/no title prefix; missing or duplicate content/title/limits/statement; marker outside content | prefix removed only on match; required markers enforced |
| SI-16.05 | one/three cells, zero/two pre, wrong header, header-only/empty table, 64/65 pairs | 64 accepted; malformed shapes parser_failure{pairing} |
| SI-16.06 | 200 unknown number, unknown text substring, 404, login redirect, challenge title/header, redirect to another number or missing num | not_found, unrecognized, auth_required, challenge, unrecognized{redirect} |
| SI-16.07 | query order, locale ignored, omitted space; space=2, extra/repeated parameters, missing num, invalid number, other paths/hosts | canonical query retained; unsupported uses zero requests |
| SI-16.08 | online/cache/offline query URL; distinct numbers share path; non-UTF-8 charset | query in cache keys/provenance/page identity; offline_miss for another number; unsupported{charset} |
| SI-16.09 | names grammar, layout mapping/inverse, both migrations, status/fsck, submit URL | stable identity/key and canonical submit URL |
| SI-16.10 | CLI fetch replay, offline by key/identity after either migration; permit/TLS/smoke host lists | exact published input/answer; one online/zero offline requests; shared host policy |

### 10.17 Project Euler

The synthetic corpus is `tests/fixtures/sites/projecteuler/`, written from scratch.
Every successful replay also verifies offline parsing without wire requests.

| Row | Cases | Expected |
|---|---|---|
| SI-17.01 | ordinary, collapsed title, image/data links and illustrative pre | output_only; zero samples; no_samples; one request only; no asset requests |
| SI-17.02 | unpublished limits, empty title | unavailable limits without warnings; title_unparsed only for empty title |
| SI-17.03 | number mismatch/prefix, missing/duplicate content/title/statement/number, title outside content | unrecognized{markers} |
| SI-17.04 | unknown number page, 404 | not_found |
| SI-17.05 | 401 verification/plain gate, 403, mixed-case verification title, shared Cloudflare markers/header | challenge; persisted cooldown; no retry |
| SI-17.06 | login redirect, other problem redirect | auth_required without following; unrecognized{redirect} |
| SI-17.07 | archives, minimal, resources, project/resources, news, recent, invalid numbers, extra paths, other host | unsupported; zero requests |
| SI-17.08 | names grammar, layout mapping/inverse, both migrations, status/fsck and canonical submit URL | stable identity/key/location and existing output-only model |
| SI-17.09 | CLI replay with linked assets, offline by key, durable challenge deadline | one online/zero offline requests; no publication for challenge; persisted cooldown |
| SI-17.10 | permit spacing, TLS hosts, fixture delivery and smoke host accounting | 5 s; concurrency 1; forty-four smoke wire hosts; answer-only smoke accepts zero samples |

### 10.18 QOJ

The synthetic corpus is `tests/fixtures/sites/qoj/`, written from scratch.

| Id | Fixture / action | Required result |
|---|---|---|
| SI-18.01 | ordinary PDF iframe page, repeated one answer name, attachment redirect | batch metadata, exact raw samples, 3 wire requests; PDF never requested |
| SI-18.02 | matching/mismatched/no title prefix, decimal time, fractional ms, unparsed memory, unrelated badges | exact title rule and limits or field-specific warnings |
| SI-18.03 | missing/duplicate page markers, 404, login, challenge | unrecognized, not_found, auth_required, challenge |
| SI-18.04 | multiple/no answer suffixes; missing/duplicate attachment link | unsupported{kind}; no_samples and one request |
| SI-18.05 | numeric 1/2/10 order, .ans/.out, subdirectories, unrelated PDF/cpp/txt, directories | exact selected bytes only, numeric order |
| SI-18.06 | both partners, missing partner, two stems/directories, duplicate entry/number, 64/65 pairs | pairing failures; 64 accepted |
| SI-18.07 | stored, deflate, descriptor with/without signature; UTF-8/ASCII names | byte-identical samples including CR and absent final LF |
| SI-18.08 | CRC/size mismatch, local/central mismatch, overlap, encryption, ZIP64, multi-disk, bad method, invalid name, truncation, >10 000 entries | parser_failure{attachment} |
| SI-18.09 | oversized selected entry/total (invalid compressed data), huge unselected file | sample_too_large before inflation; unselected contents never inflated |
| SI-18.10 | archive body >32 MiB by length or stream; body >8 MiB online/cache/revalidation | attachment_too_large with manual-test message; larger permitted archives work |
| SI-18.11 | wrong redirect shape/host/status, second redirect; final non-ZIP or non-200 | unrecognized{redirect}; parser_failure{attachment} |
| SI-18.12 | offline both logical requests, missing either cache entry, 3-request remaining budget / exhaustion after redirect | exact cached samples; offline_miss; shared budget and no partial publication |
| SI-18.13 | unsupported paths/hosts/native ids, names grammar, layout and inverse, both migrations, submit, status/fsck | stable identity, canonical problem-page submit URL; unsupported has 0 requests |
| SI-18.14 | CLI end-to-end replay in both layouts; TLS and smoke host lists | samples published exactly, offline refetch unchanged, shared host policy |
| SI-18.15 | exact Interactive badge inside content, with and without attachments link; collapsed whitespace/nested text; unparsed limits | interactive, samples [], interactive_samples_skipped, no no_samples; one page exchange, no ZIP request; title/limits and other warnings unchanged |
| SI-18.16 | green badge with another label, lower-case interactive, longer text, badge outside content, non-badge span | batch, unchanged ZIP requests and exact samples |
| SI-18.17 | Interactive badge with multiple or no answer suffixes; same badge on Universal Cup's shared parser | unsupported{kind} before ZIP for invalid QOJ submissions; Universal Cup stays batch with unchanged ZIP requests |

### 10.19 AOJ

The synthetic corpus is `tests/fixtures/sites/aoj/`. Every successful replay
also parses offline without additional wire requests.

| Row | Cases | Expected |
|---|---|---|
| SI-19.01 | ordinary description and three shuffled samples; empty strings, CR, extra LF, Unicode, absent final LF | canonical identity, ordered exact bytes, two requests |
| SI-19.02 | unknown description 404; malformed JSON, missing/mistyped members and problem_id mismatch | not_found or parser_failure{metadata}; one request |
| SI-19.03 | reactive and interactive problem, mixed case | interactive, zero samples, skipped warning; one request |
| SI-19.04 | empty array; 64/65 samples; serial gaps, repeats, zero, negative, noninteger; missing/mistyped fields, problemId mismatch | no_samples; 64 accepted; parser_failure{pairing} otherwise |
| SI-19.05 | first h1, missing/empty first title, decimal/exponent seconds, fractional ms, KB and fractional-byte memory; shared hints | collapsed first title, exact limits or field warnings, shared hints |
| SI-19.06 | challenge title/header, 403 and 429 on either host; redirects | shared failure/cooldown; no redirect followed or extra request |
| SI-19.07 | courses, challenges sources/search, legacy query, HTTP, slash/query/fragment; unsupported paths/hosts | same case-sensitive identity; unsupported costs zero requests |
| SI-19.08 | numeric/uppercase/underscore ids, leading zeroes, grammar bounds; mapping/inverse, both migrations | case preserved in identities and keys; no contests |
| SI-19.09 | two-host cache/offline, missing either entry, invocation budget exhausted between hosts; TLS transport | zero offline requests, offline_miss; no partial publication; shared host policy |
| SI-19.10 | CLI replay fetch, offline by key/identity, status/fsck in both layouts, fixture delivery and smoke hosts | exact input/answer publication; two online requests; forty-four smoke hosts |

### 10.20 LibreOJ

The synthetic corpus is `tests/fixtures/sites/loj/`. Dispatcher integration
and CLI replay tests cover cache, transport and publication behavior.

| Row | Cases | Expected |
|---|---|---|
| SI-20.01 | ordinary, two custom-checker samples, floats checker, locale fallback, >64 KiB 201 identity/gzip bodies | collapsed returned title, exact integer limits, ordered samples and checker hints; one POST |
| SI-20.02 | Interaction with present/missing samples; SubmitAnswer and unknown type | interactive samples skipped; unsupported{kind} |
| SI-20.03 | NO_SUCH_PROBLEM, other error values, malformed/non-object JSON, missing metadata, empty title, invalid limits | not_found; parser_failure{metadata}; field-specific warnings; one request |
| SI-20.04 | displayId mismatch, string or missing | unrecognized{redirect}; body-key eviction |
| SI-20.05 | missing/non-array samples, missing/mistyped partners, 0/64/65 samples | pairing failure; no_samples; accept 64; reject 65 |
| SI-20.06 | empty strings, CR/CRLF, Unicode/NBSP/entities, missing/existing/extra LF | exact UTF-8 bytes with final-LF rule only |
| SI-20.07 | exact POST/body/Content-Type, wrong method, changed/missing body, changed id/flags/whitespace | replay rejects every mismatch; every other adapter stays GET |
| SI-20.08 | same URL with two identities, copied cache entry, offline missing entry, parser failure/not_found eviction, request budget | body-dependent cache keys, zero offline requests, offline_miss, shared budget |
| SI-20.09 | challenge body/header, 403, 429, redirects, unsupported paths/hosts/numbers | shared cooldown/failures, no redirects followed; unsupported has zero requests |
| SI-20.10 | names grammar, layout/inverse, both migrations, submit URL, CLI fetch/offline/status/fsck, fixture delivery, TLS and smoke hosts | stable identity/key, exact input/answer publication, 2 s permit; forty-four smoke wire hosts |

### 10.21 UOJ

The synthetic corpus is `tests/fixtures/sites/uoj/`. The shared QOJ ZIP
reader tests (§10.18) apply unchanged; UOJ replay, dispatcher and CLI tests
add the direct-response and prose-limit cases below.

| Row | Cases | Expected |
|---|---|---|
| SI-21.01 | ordinary stored ZIP, deflate, numeric order and subdirectory `.out` partners | two logical GETs; exact raw bytes in numeric order |
| SI-21.02 | exact Chinese prose, seconds/milliseconds, MB/GB, decimal seconds and integral decimal ms | positive exact milliseconds and bytes; no badges needed |
| SI-21.03 | malformed/plain prose, wrong units or colon, duplicate labels, outside article, fractional ms, decimal memory | field-specific limits_unparsed and unavailable limits |
| SI-21.04 | PDF iframe with absent/empty article; no samples link, duplicate link, zero ZIP pairs | unavailable limits; no PDF or attachment-button request; no_samples where applicable |
| SI-21.05 | one answer suffix, duplicate same suffix, multiple suffixes or none | batch; unsupported{kind} before archive request otherwise |
| SI-21.06 | matching/mismatching/unprefixed title; missing/duplicate title, statement or article | strip only matching prefix; unrecognized{markers} for structural failures |
| SI-21.07 | direct ZIP and one-hop same-host cached download; bad shape/status/query/offsite/additional redirect | accept direct or exact one hop; rejected targets never requested |
| SI-21.08 | real-shaped 404, login redirect, challenge header/title; unsupported paths/hosts/native numbers | shared failures/cooldowns; unsupported URLs cost zero requests |
| SI-21.09 | empty sides, missing/both partners, CRC mismatch, invalid ZIP, archive/entry size refusal | raw bytes unchanged; shared QOJ pairing, integrity and size failures |
| SI-21.10 | direct/redirected cache and offline, missing entry, budget exhaustion before archive, >8 MiB archive revalidation | shared invocation budget/caps; zero offline requests; no partial publication |
| SI-21.11 | names, layout/inverse and both migrations, submit, CLI fetch/offline/status/fsck, fixture delivery, TLS and smoke | stable identity/key; exact sample publication; 2 s permit; forty-four smoke wire hosts subject to the 24-request bound |

### 10.22 USACO

The synthetic corpus is `tests/fixtures/sites/usaco/`; the CLI replay and
real-engine cache/publication checks share those exact bodies.

| Row | Fixture / check | Required result |
|---|---|---|
| SI-22.01 | sibling panel/statement, intervening elements or different parents, modern stdin/stdout, two samples, query order, HTTP, minimum/maximum cpid | panel precedes statement in document order; one canonical HTTPS request; batch, collapsed title, ordered pairs |
| SI-22.02 | input, output or both file specs; mixed-case `file `; invalid path or colliding names | valid file names recorded in creation config.io; invalid names unsupported{file_io}, no publication; refetch warns and preserves config |
| SI-22.03 | absent limits, explicit/mixed-case/decimal time, zero/fractional/overflow/duplicate time, shared hints | unavailable without warnings unless explicit invalid time; exact milliseconds or field warning; hints |
| SI-22.04 | unknown-cpid logo/navbar with optional br and one redirect script, legacy stub, extra content/text, two scripts or script before navbar, duplicate content, 404, challenge body/header | script text ignored; not_found only for unknown shape/404; unrecognized otherwise; shared challenge cooldown |
| SI-22.05 | absent/duplicate panel or statement, missing/extra h2, statement before panel, nested statement; empty/long/unprefixed title | invalid markers/order give unrecognized{markers}; nested statement still accepted; shared title rules |
| SI-22.06 | empty/no samples, CR/CRLF/entities/NBSP/br/Unicode/extra LF, 64/65 distinct pairs | §7 exact bytes, valid empty sides, no_samples; 64 accepted, 65 pairing failure |
| SI-22.07 | missing/wrong/interposed pre, output first, repeated/unpaired input, extra pre, missing sample heading | parser_failure{pairing}; no partial publication |
| SI-22.08 | wrong/extra/repeated/missing query parameters, wrong page/path/host, training/results/contest, invalid cpid/userinfo/port | unsupported; zero requests |
| SI-22.09 | names bounds, mapping/inverse, both migrations, no submit URL, CLI fetch/offline/status/fsck, cpid cache separation | stable identity/key, exact input/answer publication, unchanged offline with zero requests; other cpid offline_miss |
| SI-22.10 | fixture delivery, TLS generator/routing, permits, smoke hosts and budget | shared 2 s host policy; forty-four smoke wire hosts subject to the 24-request bound |

### 10.23 Luogu

The synthetic corpus is `tests/fixtures/sites/luogu/`; real-engine cases use
§10's real-time watchdog and the production dispatcher, cache and storage.

| Row | Case | Required result |
|---|---|---|
| SI-23.01 | ordinary ten-test limits, several samples, mirrored CF/AT and other pid prefixes | one GET, stable Luogu identity, batch, collapsed title and ordered pairs |
| SI-23.02 | different per-test limits, boundary values, missing/empty/mixed/noninteger/zero/negative/overflow arrays | maxima in ms and KB × 1024; field-specific limits_unparsed otherwise |
| SI-23.03 | HTTP 404, error template 404 and 403/500, unknown template, absent problem, pid mismatch/missing | not_found; unrecognized{markers}; unrecognized{redirect} with cache eviction |
| SI-23.04 | zero/two context scripts, wrong script type, malformed JSON, empty/missing/long name | unrecognized{markers}; parser_failure{metadata}; title_unparsed |
| SI-23.05 | missing/nonarray samples, nonpair entries, wrong string types, 0/64/65 distinct pairs | parser_failure{pairing}; no_samples; accept 64, refuse 65 |
| SI-23.06 | empty sides, CR/CRLF, Unicode/NBSP/entities/markup, leading/missing/existing/extra LF | exact UTF-8 sample bytes with final-LF rule only |
| SI-23.07 | Chinese/English hints in each content field, hints outside content, interactive prose | scoped warnings only, batch; no checker inference |
| SI-23.08 | login redirect, challenge body/header, 403, 429, redirect to record | shared failures/cooldowns; forbidden redirect target never requested |
| SI-23.09 | unsupported record/recordnew/paste and other paths, invalid pid/host/userinfo/port, host normalization | unsupported with zero requests; bare host canonicalizes to www |
| SI-23.10 | native grammar bounds/case, mapping/inverse, both migrations, submit URL, CLI fetch/offline/status/fsck | stable key/path and exact publication; zero offline requests |
| SI-23.11 | TLS generator/routing, fixture delivery, permits, smoke host accounting, wire/decoded caps and request budget | shared 2 s policy, forty-four smoke hosts; ordinary cap/budget failures without publication |

### 10.24 Szkopuł

The synthetic corpus is `tests/fixtures/sites/szkopul/`; real-engine coverage
uses §10's `run_test(move || async move { .. })` watchdog helper.

| Row | Case | Required result |
|---|---|---|
| SI-24.01 | Polish HTML, Polish PDF/English HTML, both PDF, English UI with Polish statement | 1/2/2 requests; first HTML supplies samples; English warning; PDF-only batch recorded with statement_pdf/no_samples |
| SI-24.02 | Polish/English labels, b/strong/plain paragraphs, several distinct pairs, Polish heading on English page; 64/65 pairs | document order; label-based pairing, no heading-language dependency; 65 gives parser_failure{too_many_samples} |
| SI-24.03 | missing input/answer pre, answer first, two inputs, dangling input, valid pair followed by broken label | all samples discarded, samples_unparsed/no_samples; problem still recorded |
| SI-24.04 | CR/CRLF, leading newline, entities/NBSP/br, Unicode, trailing spaces, empty sides | exact §7 bytes from the chosen language; every test has its own answer |
| SI-24.05 | title prefix and short suffix independent of key, absent suffix, uppercase/long suffix, empty title; absent/invalid memory | precise stripping and title warning; MB × 2^20; unpublished limits unavailable without warning |
| SI-24.06 | missing title/h1/nav-content/statement markers, duplicate h1, wrong PDF data or inline attributes; HTTP 404 | unrecognized{markers}; first-request not_found; no publication |
| SI-24.07 | login redirect/body, challenge body/header; bare URL 302 to canonical | shared cooldowns; login never followed; one TLS redirect hop retains identity and fixed pl header |
| SI-24.08 | PDF URL, submissions/submit, contests/list, invalid keys/host/userinfo/port | unsupported, zero requests, never request an attachment |
| SI-24.09 | native grammar bounds/case, names mapping/inverse, both migrations, no submit URL, CLI fetch/offline/status/fsck | stable key/path, exact publication; unchanged offline with zero requests |
| SI-24.10 | pl/en keys with and without Vary, copied cache entry, independent 304s, retries, replay header mismatch, budget exhaustion before second request | independent cache entries/validators, offline_miss on mismatch, fixed language on every attempt; failed fallback publishes nothing |
| SI-24.11 | fixture builder/harness, TLS generator/routing, permit spacing, smoke host accounting | shared 2 s policy; forty-four smoke wire hosts subject to the unchanged 24-request bound |

### 10.25 Universal Cup

The synthetic corpus is `tests/fixtures/sites/ucup/`; the real-engine tests
use §10's `run_test(move || async move { .. })` real-time watchdog.

| Row | Case | Required result |
|---|---|---|
| SI-25.01 | div.page-header with stage/centered headings and unrelated banner h1s, header versus document title, letter/digit title prefixes and malformed/empty prefixes, empty/long titles, decimal/invalid limits, missing/duplicate header or centered title, old h1.page-header, one/no/multiple answer suffixes | unique centered title; strip valid label prefix only; shared QOJ metadata and title/limit warnings; unrecognized markers or unsupported kind; plain QOJ/UOJ markers unchanged |
| SI-25.02 | direct mixed stored/deflate ZIP, cached-download redirect, CR/CRLF/absent final LF and two distinct pairs | 2/3 wire requests; exact inflated bytes, ordered pairs; no PDF/checker publication |
| SI-25.03 | absent/wrong-contest attachment, zero sample pairs | no archive request for unmatched link; no_samples |
| SI-25.04 | missing/both partners, CRC mismatch, invalid ZIP, oversized archive/selected entry, foreign/status/query/second redirect | shared QOJ pairing/integrity/caps failures; rejected redirect never followed |
| SI-25.05 | three-table 14-row dashboard, valid empty dashboard, unrelated tables before/after, collapsed headers, zero/two matching tables, reversed/extra/wrong headers or missing thead | select only the unique table with thead cells # and Problem; ordered same-contest members and title prefix; empty contest accepted; unrecognized{markers} for missing/ambiguous match |
| SI-25.06 | lowercase/digit/empty/long labels, duplicate labels/identities, foreign or other-contest/query/invalid-number links | parser_failure{label}, {duplicate} or {member}; no publication |
| SI-25.07 | 51 members, unknown --only label, repeated/reversed --only, exactly 50 members | one enumeration before refusal; selected bound applied after label filtering; document order preserved |
| SI-25.08 | problem/contest login redirects, contest not started, problem/contest 404, unsupported paths/hosts/number boundaries | auth_required, not_available, not_found; unsupported sends zero requests |
| SI-25.09 | native grammar, inverse mapping, both layouts/migrations, submit URL, full 14-member CLI contest fetch/status/fsck/offline | stable problem/contest keys, exact input and separate answer files, stored membership and zero offline requests |
| SI-25.10 | another contest fetches the same problem, refetch by stored identity/key | same problem key; stored URL and subsequent cache requests use the latest contest |
| SI-25.11 | direct/redirect cache reads, independent 304 validators, missing archive offline, shared request budget exhaustion | same raw bytes; offline_miss; no samples published after budget failure |
| SI-25.12 | fixture builder/harness, TLS generator/routing, permit spacing, smoke host accounting | shared 2 s policy; forty-four smoke wire hosts subject to the unchanged 24-request bound |

### 10.26 Baekjoon

The synthetic corpus is `tests/fixtures/sites/boj/`; real-engine checks use
§10's `run_test(move || async move { .. })` real-time watchdog.

| Row | Case | Required result |
|---|---|---|
| SI-26.01 | ordinary, two distinct samples with multilang/SPJ | one GET, stable identity, batch, title and exact ordered pairs; multiple_answers_hint only for SPJ |
| SI-26.02 | interactive, function and output-only labels | empty interactive samples with interactive_samples_skipped; unsupported{kind} for the latter two |
| SI-26.03 | decimal seconds with note, swapped headers, missing table, invalid/zero limits | header-based ms and MB × 2^20; field-specific limits_unparsed |
| SI-26.04 | CR/CRLF, references/NBSP/br, Unicode, empty side, trailing spaces and existing/missing/extra LF | exact §7 bytes; separate answer file for every test |
| SI-26.05 | gaps, missing input/output, duplicates, invalid ordinals/class, 0/64/65 samples | parser_failure{pairing}; no_samples for 0; accept 64, refuse 65 |
| SI-26.06 | 404, login redirect, challenge, missing/empty title, redirects to status/submit | shared failures; refused target never requested; title warning for empty recognized title |
| SI-26.07 | www normalization, unsupported paths including robots exclusions, invalid native numbers | canonical bare host request; unsupported with zero requests |
| SI-26.08 | names/inverse mapping, both layouts/migrations, submit URL, CLI fetch/offline/status/fsck | stable key/path and exact publication, unchanged offline with zero requests |
| SI-26.09 | fixture builder/harness, TLS generator/routing, permit spacing, rotated smoke host accounting | 2 s policy, forty-four smoke wire hosts; unchanged 24-request ceiling |

### 10.27 SPOJ

The synthetic corpus is `tests/fixtures/sites/spoj/`; markup source and pending
real cases are stated in §8.23. Real-engine checks use §10's real-time watchdog.

| Row | Case | Required result |
|---|---|---|
| SI-27.01 | single block with bold Input/Output labels, two blocks, four blocks, all four heading spellings and mixed case | one GET; exact ordered distinct sample pairs, matching title/code and batch kind |
| SI-27.02 | seconds, decimal seconds, forward/reversed time range, invalid/fractional-ms/zero time, invalid memory | whole-ms maximum, MB × 2^20; field-specific limits_unparsed |
| SI-27.03 | mismatched code, missing/duplicate name, metadata table or body | unrecognized{markers}; no publication |
| SI-27.04 | odd/zero blocks, missing heading, unlabeled single block, missing/duplicate/reversed/ambiguous labels, nested blocks | keep recognized problem with no_samples and samples_unparsed |
| SI-27.05 | CR/CRLF, references/NBSP/br, Unicode, inner spaces/tabs, boundary blanks, empty sides, 64/65 pairs | exact section bytes and separate answer file for each test; accept 64, parser_failure{too_many_samples} for 65 |
| SI-27.06 | interactive phrase, informational Resource/breadcrumb, English hints | skip interactive samples with warning; batch otherwise; tolerance/multiple-answer hints |
| SI-27.07 | 404, Cloudflare 403/title, login redirect, redirects to status/ranks/submit | shared failures/cooldowns; refused targets never requested |
| SI-27.08 | bare host, optional slash, uppercase/digit/underscore code boundaries; lowercase, invalid codes, category/list/status/ranks/submit/contest/foreign host paths | canonical www URL and stable identity; unsupported sends zero requests |
| SI-27.09 | names/layout/inverse, both migrations, submit, CLI fetch/offline/status/fsck | stable key/path, exact input and answer publication; zero offline requests |
| SI-27.10 | fixture builder/harness, TLS generator/routing, host permits and smoke rotation | 2 s shared policy; forty-four smoke wire hosts within unchanged 24-request ceiling |

### 10.28 Eolymp

The synthetic corpus is `tests/fixtures/sites/eolymp/`; dispatcher and
storage checks use §10's real-time watchdog. No real page text is included.

| Row | Case | Required result |
|---|---|---|
| SI-28.01 | ordinary one example; three examples; zero; exactly 20; over 20 | 3/7/1/41 requests; ordered distinct raw pairs; zero warns no_samples; over 20 parser_failure{pairing} after one request |
| SI-28.02 | language prefix, www/basecamp, HTTP/slash/query/fragment, native 1 and 9999999 | canonical bare-host GET, stable identity/key and layout |
| SI-28.03 | HTTP 404 with NEXT_HTTP_ERROR_FALLBACK;404; non-PROGRAM type; mismatched number | not_found; unsupported{kind}; unrecognized{markers}; no sample requests |
| SI-28.04 | missing/duplicate problem, constraints and examples; Loading-only page | unrecognized{markers}; rendered examples ignored |
| SI-28.05 | wrong ref host/scheme/userinfo/port/query/fragment/path/case/empty name; missing output; wrong child; index gap/zero/leading zero/number | parser_failure{pairing}; no asset requested |
| SI-28.06 | input/output 404, asset 201, asset redirect | parser_failure{pairing}, no publication; refused redirect never followed |
| SI-28.07 | empty/long/escaped title; zero/invalid/missing/numeric/signed/fractional/overflow limits | collapsed string title or title_unparsed; field-specific limits_unparsed; CPU ms and memory bytes |
| SI-28.08 | split type-1 chunks, ignored chunk types, JSON whitespace/reordered fields/escaped braces and anchors, malformed/non-string chunks, Flight cap | real JSON values, document-order concatenation; parser_failure on malformed chunks or over 8 MiB |
| SI-28.09 | raw CR/CRLF, Unicode/NBSP, NUL, empty side, trailing whitespace, absent/extra final LF; repeated refs | exact raw bytes as Library Checker; preserve order and count without deduplication |
| SI-28.10 | challenge HTML/header/403 and signin redirect | shared challenge/auth failures and durable cooldowns; login never requested |
| SI-28.11 | /compete, /signin, /problems lists, /users, unrelated paths, malformed language prefix, leading-zero/0/8-digit ids, foreign host/userinfo/port | unsupported with zero requests |
| SI-28.12 | names/inverse, site/flat layouts and both migrations, submit URL; CLI fetch/offline/status/fsck, failed sample | stable key/path and canonical submit; exact publication, unchanged offline with zero requests, no partial problem |
| SI-28.13 | seven-request budget boundary, missing cached asset, budget failure between assets, wire cap, page/asset TLS | all logical requests share budget/cache/caps; offline_miss and budget failure publish nothing; both TLS hosts verified |
| SI-28.14 | fixture reproducibility/builder/harness, permit routing/spacing, smoke host count/rotation | 2 s separate host entries, forty-four smoke wire hosts, unchanged 24-request ceiling |

### 10.29 oj.uz

Synthetic fixtures use the shared dispatcher harness and §10 watchdog.
`tests/cli_fetch/ojuz.rs` covers publication through the binary in both layouts;
HTTP conformance covers budgets, offline cache, TLS and optional transport failure.
The Library Checker checker tests continue to exercise the unchanged old format.

| Row | Case | Required result |
|---|---|---|
| SI-29.01 | batch PDF viewer without attachments; markdown/viewpdf note | one canonical GET; page title/limits, no samples, no PDF request |
| SI-29.02 | plain ZIP with two pairs, natural 2 before 10, `.ans`, CR/CRLF/NBSP/final LF; multiple directories and arbitrary stems | two requests; normalized distinct ordered samples; unchanged `attachments.zip` |
| SI-29.03 | grader.*, .h, stub.*, manager.* anywhere in archive | grader_task and no_samples, zero pairs, unchanged archive saved, no configuration |
| SI-29.04 | ZIP 404/201, corrupt archive, redirect, over wire cap, budget exhausted before archive | page metadata committed, attachment_unavailable, no archive/samples; refused redirect never followed |
| SI-29.05 | empty ZIP, no pairs, unpaired files, empty sample sides | valid empty results save archive; unpaired ignored; empty sides remain empty |
| SI-29.06 | non-ZIP only; PDF then first uppercase ZIP then another ZIP | one/two requests; only selected first ZIP requested |
| SI-29.07 | wrong attachment host/scheme/path/query/fragment | parser_failure{attachment}, one request |
| SI-29.08 | Output only; Interactive; Communication; unknown/missing labels | output_only or unsupported{kind}, no attachment request for refused kinds |
| SI-29.09 | integer ms/MiB/MB; sec/s, KiB/KB; invalid/fractional/zero/overflow limits; empty/long title | exact quantities or field-specific warnings; title_unparsed as applicable |
| SI-29.10 | missing/duplicate title header, missing h1, duplicate limits, missing/duplicate statement | unrecognized{markers} after one request |
| SI-29.11 | 200 error-page 404; HTTP 404; challenge; login redirect | not_found, shared challenge/auth failure and host cooldowns; no login request |
| SI-29.12 | lists/source/submit/statistics/submissions/contests; empty/65-byte/hyphenated/encoded IDs | unsupported, zero requests |
| SI-29.13 | www/locale normalization; 64-byte ID; native case, underscore; key inverse and case collision; submit URL | stable case-sensitive identity/key, both layouts and both migrations, canonical view/submit URLs |
| SI-29.14 | first publication; identical refetch; owned upstream change; user reverts to earlier bytes; occupied regular/non-regular name | no-clobber; unchanged; atomic replacement with attachment predecessor; attachment_kept_edited without claiming user bytes |
| SI-29.15 | creation/replacement crash after asset publication; fsck recovery/status; offline refetch in both layouts | shared commit marker and unchanged recovery; attachment side/role provenance; zero offline requests |
| SI-29.16 | paired host permits and verified TLS, shared budget/cache, missing cached archive | 2 s separate permits; shared invocation cap; optional unavailable archive or required-page offline_miss; PDF and second ZIP never requested |
| SI-29.17 | fixture reproducibility/private builder/harness, site lists and smoke rotation | deterministic bytes; both hosts accepted; forty-four smoke wire hosts within unchanged 24-request ceiling; valid metadata-only/grader tasks accepted |
| SI-29.18 | Library Checker first/refetch/edited/recovery/status tests | existing checker.cpp history, journal keys, limits and configuration behavior unchanged |

### 10.28 Placeholders (fixture-transport rows; `http-test-hooks`)

- `SI-28.01` For each §8.3 class, a recorded first-fetch failure plus
  `--create-on-failure` → `placeholder: "created"`. The request count
  equals that of the run without the flag: placeholder creation sends no
  request.
- `SI-28.02` The same with `--offline` and an empty cache: `offline_miss` →
  created, 0 wire requests, no permit directory touched.
- `SI-28.03` A Universal Cup problem URL inside contest 1 →
  `[problem] url` is the request-context URL. A later successful fetch
  through contest 2 updates `url` and keeps the key (§8.21).
- `SI-28.04` Timus, USACO and Szkopuł URLs keep their identity query in
  the recorded `url`, and `cpf fetch .` of the placeholder sends exactly
  the canonical request.
- `SI-28.05` A contest enumeration of 3 members whose second member fails
  with `challenge`: the challenge cooldown is persisted as today. The
  third member is then requested, or refused by the cooldown, exactly as
  without the flag. The approval prompt (forced terminal) is printed once,
  after the third member and before membership.

### 10.30 Recognised sites (C33)

Pure table tests in `src/sites/recognized.rs` cover every §8.26 form, host
alias, scheme, trailing slash, ignored query, parameter order and case rule;
contest forms always give `contest_no_parser`. Invalid hosts/forms, missing or
duplicate identity parameters, out-of-grammar ids, UVa/Live Archive PDF links,
ACMP `id_problem`, unknown HackerEarth kinds and LightOJ contest problems are
refused without requests. Tables exercise grammar boundaries, composite dots,
exactly 64-byte keys versus `identity_too_long`, every new site's key inverse,
`SITES` uniqueness/grammar coverage, Codeforces EDU and Kattis aliases.

`tests/cli_fetch_recognized.rs` uses `http-test-hooks` with an empty replay
(which fails on any request): unapproved first fetch exits 12 with a hint and
`placeholder: "not_requested"`; flag/prompt approval creates the canonical
placeholder, exits 9 and remains not fetched in status/ls, in both layouts.
Prompt `n` declines, human/prompt text names `no_parser`, offline never gives
`offline_miss`, refetching `.` exits 12 and preserves problem bytes, and
contest refusal never prompts or writes. EDU creates `codeforces-edu279653-a`
with zero requests. A Kattis instance fetch replays only an open.kattis.com
page and commits `kattis:hello` normally. The placeholder CLI example uses HDU.
Sites still in §8.26 and EDU have no
submit URL. No private fixtures are added for recognised sites.

### 10.31 TIOJ (C34)

Synthetic cases from `scripts/c34_fixtures.py` run through
`sites::fixtures::synthetic_replay_cases`; TLS, cache and budget cases are in
`http::conformance::fetch::c34`. `tests/cli_fetch/tioj.rs` covers publication,
status, fsck, offline refetch and migration in both layouts. No Rust tests
are run locally for C34; CI runs these with `http-test-hooks`.

| ID | Case | Required observation |
|---|---|---|
| SI-31.01 | ordinary one pair, three distinct pairs, no sample panels, 64/65 pairs | one GET; exact ordered samples; no_samples for zero; too_many_samples for 65 |
| SI-31.02 | two limit rows with maxima in different rows, zero/invalid cells, zero rows, one invalid column | independent maximum ms/KiB × 1024, field-specific limits_unparsed |
| SI-31.03 | matching header with help link, missing header, duplicate table/title, missing title, identity mismatch | help ignored, required markers exactly once; unrecognized{markers} |
| SI-31.04 | input/output k mismatch, duplicate k, missing/duplicate pre | parser_failure{pairing} without publication |
| SI-31.05 | empty/long title, collapsed title whitespace | title_unparsed or collapsed title |
| SI-31.06 | CRLF/CR, Unicode, entities/NBSP, empty sides, literal //No Input; ignored Description panel | exact shared normalized bytes, prose retained, no statement samples |
| SI-31.07 | HTTP 404, Cloudflare 200/403, login, wrong-problem and same-identity redirects | not_found, challenge and durable cooldown, auth_required, unrecognized; refused target never requested |
| SI-31.08 | existing URL/native/key grammar and aliases; contest refusal; submit | unchanged identity/canonical URL; contest_no_parser before HTTP; validated submit URL |
| SI-31.09 | CLI fetch, offline by key/identity, status/fsck, both layouts and migrations | exact input/answer files, unchanged offline with zero requests |
| SI-31.10 | verified TLS endpoint, 199-request boundary, exhausted invocation, missing cache; fixture reproducibility/private builder/harness, courtesy and smoke rotation | one GET; shared budget/offline_miss; 2 s, 44 smoke wire hosts within 24-request ceiling |

### 10.32 CodeChef (C34)

The same synthetic harness and `http::conformance::fetch::c34` cover the
PRACTICE endpoint; `tests/cli_fetch/codechef.rs` checks API provenance and
canonical page metadata through publication and both layout migrations.

| ID | Case | Required observation |
|---|---|---|
| SI-32.01 | ordinary one pair, three distinct pairs, zero pairs, 64/65 active pairs | exactly one PRACTICE API GET; ordered samples; no_samples for zero; too_many_samples for 65 |
| SI-32.02 | HTTP 404, status:error with HTTP 200 | not_found |
| SI-32.03 | identity mismatch, missing/wrong required members, non-JSON 200, malformed JSON, non-UTF-8, over 8 MiB | unrecognized{markers}; no publication |
| SI-32.04 | empty/long/collapsed title, max_timelimit 2.5, integer, rounding, zero/invalid/missing | title and field-specific time warnings; nearest ms; memory unavailable without warning |
| SI-32.05 | isDeleted true with malformed fields, missing sampleTestCases/components, later non-string sample | deleted skipped; malformed sample data discards all pairs with samples_unparsed and no_samples |
| SI-32.06 | CRLF/CR, Unicode/NBSP, empty sides, absent final LF | shared canonical sample bytes and separate answer files; body markdown ignored |
| SI-32.07 | Cloudflare 200/403, login, HTML/other-problem and same-identity API redirects | challenge/cooldown; auth_required; robots-excluded HTML never requested |
| SI-32.08 | contest-problem alias, original native/key/URL rules, contest-list refusal, submit | same PRACTICE request and codechef identity; canonical /problems URL; contest_no_parser; validated submit |
| SI-32.09 | CLI fetch, offline refetch, status/fsck in both layouts/migrations; C33 placeholder moved to HDU | API provenance, canonical problem.toml URL, exact samples, zero offline requests; remaining no_parser behavior unchanged |
| SI-32.10 | TLS, cap/budget/cache, fixture reproducibility/private builder/harness, courtesy and smoke rotation | shared transport/caps/budget, 2 s; 44 smoke wire hosts within 24-request ceiling |

### 10.33 ZeroJudge (C34)

The same synthetic harness and `http::conformance::fetch::c34` exercise the
API; `tests/cli_fetch/zerojudge.rs` covers canonical page metadata versus API
provenance, publication, both layouts/migrations, offline, status and fsck.
`scripts/test_c34_fixtures.py` checks all three fixture trees byte for byte,
expected normalized JSON samples and private delivery adapter acceptance.

| ID | Case | Required observation |
|---|---|---|
| SI-33.01 | ordinary one pair, three distinct pairs, zero, 64/65 pairs | one ShowProblem.api GET; exact order, no_samples for zero, too_many_samples for 65 |
| SI-33.02 | HTTP 404, identity mismatch, success:false, missing/wrong required members, non-JSON/malformed/non-UTF-8/oversized JSON | not_found or unrecognized{markers}; no publication |
| SI-33.03 | Strict/Tolerant versus Special | batch versus unsupported{kind} |
| SI-33.04 | unequal sample arrays, non-string samples | parser_failure{pairing} or unrecognized{markers} |
| SI-33.05 | empty/long/collapsed title; maximum testdata seconds, rounded ms; zero/invalid/empty testdata and memory | title_unparsed; independent time/memory warnings; MB × 1048576 |
| SI-33.06 | CRLF and lone CR strings, Unicode/NBSP, absent final LF and empty sides | normalized sample bytes, each pair distinct and with its own answer |
| SI-33.07 | Cloudflare 200/403, /Login, different-problem and same-identity redirects | shared challenge cooldown, auth_required, unrecognized before following |
| SI-33.08 | unchanged raw-query identity/key/grammar/URL forms, contest refusal, submit | canonical ShowProblem URL, stable lower-case key, contest_no_parser, validated submit |
| SI-33.09 | CLI fetch/offline/status/fsck, both layouts and migrations | API provenance, canonical URL in problem.toml, unchanged offline with zero requests |
| SI-33.10 | verified TLS, shared budget/cache/caps, fixture generation/delivery/harness, courtesy, host count/rotation | 2 s permit, no partial publication; 44 smoke wire hosts under unchanged 24-request ceiling |

### 10.34 acmp and per-adapter charsets (C35)

`sites::dom::charset::tests` covers strict decoding. The synthetic replay
harness runs every `tests/fixtures/sites/acmp/` case; generation and independent
sample/encoding checks are in `scripts/test_acmp_fixtures.py`. CI also runs
`http::conformance::fetch::acmp`, the shared storage replay/refetch tests,
`tests/cli_fetch/acmp.rs`, permit/process tests, submit tests and the offline
live-smoke rotation tests. No live pages are needed for these tests.

| ID | Case | Required observation |
|---|---|---|
| SI-34.01 | Windows-1251 Content-Type, meta http-equiv, meta charset; cp1251/x-cp1251/WINDOWS-1251 labels; Cyrillic and references | strict decode to Unicode, entities still decoded, samples stored as UTF-8 |
| SI-34.02 | UTF-8 BOM plus legacy meta/header; malformed BOM body | BOM wins and is removed; invalid remainder gives parser_failure{utf8} |
| SI-34.03 | windows-1251 without opt-in; utf-16/koi8-r with only WINDOWS_1251 opt-in; undeclared non-UTF-8; meta after byte 1024 | unsupported{charset} for unapproved labels; parser_failure{utf8} without an in-range declaration; existing adapters retain error precedence |
| SI-34.04 | byte prescan over Cyrillic, declaration order/templates, Content-Type override; invalid Shift_JIS lead/trail | byte count and declaration precedence preserved; parser_failure{encoding} with no replacement |
| SI-34.05 | one pair, three distinct pairs including br input, zero without table, 64/65 pairs | one canonical GET; exact ordered pairs; no_samples for zero; pairing failure for 65 |
| SI-34.06 | 200 Russian missing-problem page with no h1; HTTP 404; shared challenge 200/403 | not_found or challenge with shared cooldown |
| SI-34.07 | identity mismatch/missing/duplicate td, missing/duplicate h1, CSS h1 text | unrecognized{markers}; style text never counts as an element |
| SI-34.08 | collapsed/empty/long title; comma 0,5 seconds; half-up 0.5005; NBSP; earlier limits before h1 | title or title_unparsed; 500/501 ms; use first center > i after h1 |
| SI-34.09 | time missing with memory present, memory zero, invalid/zero/overflow time and memory | independent limits_unparsed{time_ms|memory_bytes}, other field survives |
| SI-34.10 | wrong th text, td header, k out of order, missing cell, duplicate/empty table | parser_failure{pairing}, no publication |
| SI-34.11 | legacy page declared koi8-r; migrated UTF-8 page; header override | unsupported{charset}; UTF-8 still parses; header wins |
| SI-34.12 | Cyrillic/entities/NBSP, CRLF/CR, br, trailing LF, empty sides | exact shared normalized UTF-8 samples and separate answers, no duplicate pairs |
| SI-34.13 | aliases/query/native grammar, submit, login/wrong-identity redirect | stable identity/key/canonical URL and validated submit; refused target never requested |
| SI-34.14 | CLI fetch/offline refetch/status/fsck, both layouts and migrations | exact publication, unchanged offline with zero requests, raw body_sha256 preserved |
| SI-34.15 | TLS, final request-budget slot, exhausted budget, cached legacy response and missing cache | verified single GET; offline decodes raw bytes again; offline_miss without publication |
| SI-34.16 | fixture generation/private builder/harness, all fixture wire hosts intercepted, courtesy and smoke rotation | reproducible raw bytes; 2 s permit; 44 smoke wire hosts under unchanged 24-request ceiling |

### 10.35 Saved pages (C42; synthetic fixtures, no network)

| Row | Input | Required result |
|---|---|---|
| SI-35.01 | one existing synthetic page for every supported §8.31 adapter, replay and saved file, offline on/off | identical published metadata and sample bytes; no cache or permit/cooldown files for saved mode |
| SI-35.02 | every other adapter, missing input; all registered site identities | explicit support decision for every adapter; unsupported{from_html}, no input read or workspace write; §8.26 remains no_parser |
| SI-35.03 | saved refetch of a fetched problem / placeholder, user test registered | usual sample revisions; user tests retained; a failed refetch leaves problem bytes unchanged |
| SI-35.04 | canonical same identity / other identity / unresolvable; og:url fallback and canonical precedence | same accepted; other / unresolvable unrecognized{redirect}; no HTTP state |
| SI-35.05 | saved challenge / login pages | challenge / auth_required; no placeholder or cooldown |
| SI-35.06 | over-cap input; stdin; missing / non-regular input | hard-bound failure (12); stdin succeeds; input usage failures (2) precede workspace writes |
| SI-35.07 | contest, section, several targets, unknown site, bulk flags, create-on-failure conflict | usage (2), naming --from-html |
| SI-35.08 | UTF-8 with/without BOM; acmp meta Windows-1251; UTF-8-only parser with legacy meta | ordinary decoding and canonical bytes; unsupported{charset} |
| SI-35.09 | file provenance in report, history and recovery journal | no local path or HTTP status; raw byte hash, source=file; new schema readers and old schema compatibility |


### 10.36 POJ and the HTTP exception

| ID | Input / condition | Required result |
|---|---|---|
| SI-36.01 | canonical HTTP POJ, www input, query order and identity grammar | one HTTP GET, stable canonical URL/key/layout; any cid → contest_no_parser, missing/repeated id or other path → unsupported{url} |
| SI-36.02 | HTTPS adapter HTTP request; POJ wrong host/port/scheme; plain client HTTPS/wrong host | zero requests/connections; existing https_only refusal retained |
| SI-36.03 | HTTP same-host upgrade, offsite/port/userinfo, later downgrade; HTTPS adapter HTTP redirect | upgrade uses HTTPS client; forbidden target never sent; redirect_offsite/userinfo unchanged |
| SI-36.04 | HTTP proxy order, empty fallbacks, invalid/credential values, NO_PROXY; HTTPS proxy order | http_proxy → HTTP_PROXY → ALL_PROXY → all_proxy; HTTPS_PROXY → https_proxy → ALL_PROXY → all_proxy unchanged; credentials refused even overridden/bypassed |
| SI-36.05 | ordinary/classic/unquoted/uppercase page, case-time limit, bad/duplicate/overflow limits, special judge | exact title, independent limit warnings, case time overrides total, batch and multiple_answers_hint |
| SI-36.06 | one/two numbered pairs, entities/br/final LF; absent or unpairable sample headings/missing pre | ordered canonical distinct pairs; no_samples or samples_unparsed plus no_samples, problem retained |
| SI-36.07 | unknown marker/no required markers, login redirects | not_found (unverified marker), unrecognized{markers}, auth_required; login target never requested |
| SI-36.08 | plain loopback server, cache scheme distinction, HTTP/HTTPS-final offline entries, CLI status/fsck/layout migration/saved HTML | plain request needs no TLS; schemes differ in keys; zero offline requests; ordinary shared publication and validation |
| SI-36.09 | fixture builder/harness, smoke rotation, submit, doctor | reproducible fixtures, 2 s/concurrency 1; 44 smoke wire hosts under 24-request ceiling; submit display only; doctor makes no TLS probes |

### 10.37 NTUCPC

The synthetic corpus is `tests/fixtures/sites/ntucpc/`. Its problem rules are
§8.27; §8.33 adds URL and contest rules. Fixtures are reproducible with
`scripts/ntucpc_fixtures.py`, independently checked by
`scripts/test_ntucpc_fixtures.py`, and replayed by `sites::fixtures`.
`http::conformance::fetch::ntucpc` covers TLS, cache and shared budgets;
`tests/cli_fetch/ntucpc.rs` covers durable selection and workspace behavior.

| IDs | Verification |
|---|---|
| SI-37.01–37.03 | problem fixtures, resolution/submit tests, TLS conformance, CLI publication |
| SI-37.04–37.06 | contest and unsupported fixtures; independent sample/member and reproducibility checks |
| SI-37.07 | CLI --only/bound/placeholder/offline/status/fsck/layout tests and shared-budget conformance |

### 10.38 laptrinhonline.club

The synthetic corpus is `tests/fixtures/sites/laptrinhonline/` (§8.34). Every
successful replay also verifies an offline fetch without wire requests.

| ID | Input / condition | Required result |
|---|---|---|
| SI-38.01 | `https://`/`http://`, `www`, trailing slash, query, fragment, digit-leading code | one GET to the canonical apex URL; `www` never requested; stable identity/key/layout |
| SI-38.02 | ordinary `h4 Ví dụ` with `p > strong` labels and `pre > code`; colon labels; `Đầu vào`/`Đầu ra`; `Dữ liệu vào`/`ra`; two examples; marker as `p > strong`; upper-case and decomposed spellings; entities | ordered canonical pairs |
| SI-38.03 | format sections before the marker; no marker; dmoj.ca-style `Sample Input` headings (also beside labels) | only marked pairs; `no_samples`; dmoj.ca rule used unchanged |
| SI-38.04 | label without `pre`, output first, two inputs, dangling input; 64 and 65 pairs | `samples_unparsed` + `no_samples`, problem retained; 64 accepted, 65 `parser_failure{too_many_samples}` |
| SI-38.05 | page with three comment `div.content-description` blocks, one holding `Input` and `pre`; statement not a direct child of `div#content-left`; two direct children; none | statement found, comments ignored; `unrecognized{markers}` |
| SI-38.06 | 404 `No such problem`, login redirect, challenge header, redirect to another problem | `not_found`, `auth_required`, `challenge`, `unrecognized{redirect}`; one request, target never requested |
| SI-38.07 | `/contest/<key>` and descendants | `unsupported{contest_no_parser}`, zero requests |
| SI-38.08 | PDF, submit, editorial, rank, problem lists, submissions, user, API, root, other host, port, uppercase/hyphen/underscore/over-long/empty code | `unsupported{url}`, zero requests |
| SI-38.09 | interactive phrase, tolerance phrase, 977M/2.5s limits | interactive skip; hint warning; exact limits |
| SI-38.10 | names grammar bounds, flat/site mapping and inverse, submit URL, CLI replay fetch (www input), offline, status/fsck, both layouts, saved page | stable identity/key, exact input/answer publication, one online/zero offline requests |
| SI-38.11 | TLS fixture host, permit spacing, fixture builder/harness count, smoke rotation | 2 s policy; 44 smoke wire hosts under the 24-request ceiling |

### 10.39 NZOI Training

Synthetic cases from `scripts/nzoi_fixtures.py` run through
`sites::fixtures::synthetic_replay_cases`; TLS, 404, cache, budget and
redirect cases are in `http::conformance::fetch::nzoi`. `tests/cli_fetch/nzoi.rs`
covers publication, status, fsck, offline refetch and migration in both
layouts, and the refusals that send nothing. No Rust tests are run locally for
this adapter; CI runs them with `http-test-hooks`.

| ID | Case | Required observation |
|---|---|---|
| SI-39.01 | problem URL forms (HTTP, trailing slash, query, fragment, id bounds); `/contests/<c>` and descendants; submit, files, list, accounts, `/upcoming`, `/past`, root and other paths | one canonical GET; `contest_no_parser`; every other path `unsupported{url}`; zero requests |
| SI-39.02 | ordinary two-sample page; Pygments multi-line spans with entities and NBSP; empty output; 64 and 65 pairs | exact ordered canonical samples; 65 gives too_many_samples |
| SI-39.03 | MathJax in the statement with tolerance prose; tolerance text only in a preview span; "any valid answer"; the word "interactive" | tolerance_hint once from TeX-free prose; preview dropped; multiple_answers_hint; kind batch |
| SI-39.04 | statement `h3 Sample Input 1:` and `pre > code`; no `ul.samples`; empty list | explanation never taken as a sample; no_samples |
| SI-39.05 | 0.5 s, 1.0 s, 2.5 s, singular units; 64 and 100 megabytes; unknown, zero, sub-millisecond, fractional, bare and overflow values | exact limits; independent `limits_unparsed{time_ms}` / `{memory_bytes}` |
| SI-39.06 | missing or duplicate time or memory label; missing title box, duplicate box or h1, missing container or statement | unrecognized{markers} |
| SI-39.07 | file input value, file output value, empty value; missing I/O lines | unsupported{file_io} without publication; missing lines are standard I/O |
| SI-39.08 | output or input side missing, wrong or skipped number, heading mismatch, missing or extra `pre`, two `ul.samples` | parser_failure{pairing} without publication; two lists unrecognized{markers} |
| SI-39.09 | HTTP 404, login redirect, other-problem and submit and contest redirects, off-site redirect, same-identity redirect, Cloudflare 200/403 | not_found; auth_required; unrecognized{redirect}; redirect_offsite; one more hop followed; challenge and durable cooldown; refused target never requested |
| SI-39.10 | title with entities and whitespace, Unicode, empty, 1024 and 1025 bytes | collapsed title; title_unparsed over bounds |
| SI-39.11 | CLI fetch, offline by key/identity, status/fsck, both layouts and migration; saved page (`--from-html`) | exact sample files; unchanged offline with zero requests; replay and saved page publish identical bytes |
| SI-39.12 | verified TLS endpoint, 199-request boundary, exhausted invocation, missing cache; fixture reproducibility, private builder and harness count; courtesy; smoke rotation | one GET; shared budget/offline_miss; 2 s; 44 smoke wire hosts within the 24-request ceiling |

### 10.40 infoarena

Synthetic fixtures run through the shared replay/cache harness. Python checks
reproducibility, independently extracts cell bytes, and exercises the private
bundle builder. Rust tests are added for CI; no local Rust compilation is used.

| ID | Case | Required observation |
|---|---|---|
| SI-40.01 | HTTP/www/uppercase host, trailing slash, attach-list query, fragment; slug bounds 54/55 and invalid characters; contest, archive, monitor, login and user paths | canonical apex HTTPS GET, stable identity/key/layout; invalid paths send zero requests; contests give contest_no_parser |
| SI-40.02 | logo h1 outside main; sidebar form with duplicate labels; nested table before direct metadata; missing/duplicate wiki or title; missing time and duplicate memory labels; comma-below labels; empty/1024/1025-byte title | only scoped metadata and title; markers refusal for required structure; title_unparsed for empty or oversized text |
| SI-40.03 | file/file, stdin/stdout, mixed I/O; no comma, empty side, literal inner spaces/comma in names, ../x.in and colliding names | validated C64 description; new [config] io and file_io_recorded; standard I/O omits override; invalid names unsupported{file_io}, no publication |
| SI-40.04 | two rows, two example tables, lone 376 without br, edge spaces/tabs, entities, br plus source newline, raw CR/LF, trailing empty lines; no examples; wrong row count or empty cell; 64/65 pairs | exact ordered distinct samples and final LF; no_samples; pairing refusal; too_many_samples at 65 |
| SI-40.05 | 1.25 sec, 0.025 sec, 256000 kbytes; malformed, zero, fractional-ms and overflow values; English hints; Rocket Loader script | exact positive limits or independent limits_unparsed warning; batch kind; shared hints; script type ignored |
| SI-40.06 | 302 to own ?action=edit with other params or trailing slash, login, another problem with action=edit, offsite; same-identity attach-list redirect; shared challenge marker | not_found/auth_required/unrecognized{redirect}/redirect_offsite without target request; same identity follows; challenge uses shared cooldown |
| SI-40.07 | first fetch and offline refetch, file and standard I/O, both layouts, migration, status/fsck, saved HTML | C64 config on creation; unchanged offline with zero requests; exact files and clean fsck; saved page uses identical parser |
| SI-40.08 | apex TLS GET, empty offline cache, exhausted invocation budget, courtesy processes, fixture builder and smoke rotation | verified infoarena.ro SAN; offline_miss/budget without sends; 2 s and concurrency 1; 44 smoke wire hosts with rotation within 24 requests |

### 10.41 Acepta el Reto

Synthetic cases run through `sites::fixtures::synthetic_replay_cases` and
its shared cache/offline checks. Python verifies reproducibility, independent
sample bytes, decimal-comma limits and the private bundle builder. TLS and
budgets use `http::conformance::fetch::aceptaelreto`; CLI tests cover
publication and migration in both layouts. Rust tests are added for CI;
no local Rust compilation is used.

| ID | Case | Required observation |
|---|---|---|
| SI-41.01 | HTTP/www/uppercase host, id bounds, potw/reordered query, static v001/00 and v009/07; missing/repeated id, bad static digits, volume/category and other paths | one canonical apex HTTPS GET with id query; stable identity/key/layout; static aliases 100/907; refused forms send nothing; contest_no_parser for volume/category |
| SI-41.02 | noscript banner before title, later footer h1, collapsed entities, absent/empty/1024/1026-byte title | last preceding h1; no title fallback; title_unparsed outside bounds |
| SI-41.03 | each required div missing or duplicated; missing/duplicate scoped limits; HTTP 200 no markers, unknown-id message, message with exercise; challenge plus unknown message | unrecognized{markers}; not_found only without exercise; challenge checked first |
| SI-41.04 | 2,000 s, range 1,000-2,000 s (also reversed), 0,500 s, whole seconds and exact ms; 65536 KiB; 2.000 s, 2 seg, missing small, duplicate time, sub-ms/zero/overflow/malformed memory | positive exact limits or independent limits_unparsed warnings; maximum range endpoint; outside limits ignored |
| SI-41.05 | leading/trailing spaces, CRLF, entities, one final LF; multiple test cases in one pair; zero/two pre or empty pre on either side | exact canonical bytes; exactly one pair; malformed samples give parser_failure{pairing} without publication |
| SI-41.06 | login and login-prefix redirect, other id, offsite, same id with potw; English tolerance/multiple-answer prose | auth_required/unrecognized{redirect}/redirect_offsite without target request; same identity follows; batch and standard I/O with shared hints |
| SI-41.07 | CLI replay, offline by key/identity, status/fsck, both layouts and migration, saved static alias | exact sample files; unchanged offline and saved mode send zero requests; clean fsck; canonical URL stored |
| SI-41.08 | apex TLS GET and query request target, different-id cache keys, empty offline cache, exhausted budget; courtesy processes, fixture builder/harness count, SAN renewal and smoke rotation | verified aceptaelreto.com SAN; query retained; offline_miss/budget without sends; 2 s and concurrency 1; 44 smoke wire hosts, full corpus 56/58 requests for one/two Library Checker examples, rotated runs within 24 |

### 10.42 ECNU Online Judge (EOJ)

Synthetic replay cases in `tests/fixtures/sites/ecnu/` run through the shared
public/private harness. `scripts/test_ecnu_fixtures.py` checks deterministic
rebuilding, independently decoded sample bytes, unique pairs, request counts,
private archive delivery and registrations. Rust conformance/CLI tests are
in `src/http/conformance/fetch/ecnu.rs`, `tests/cli_fetch/ecnu.rs` and the
shared saved-page suite.

| ID | Case | Expected |
|---|---|---|
| SI-42.01 | ordinary, two samples, description only, statement p/strong limit labels | one canonical GET; ordered pairs or no_samples; header-only limits |
| SI-42.02 | title mismatch, missing/duplicate header/body/title, missing title class, empty/1024/1025-byte title | strict markers; title_unparsed only for unavailable title text |
| SI-42.03 | decimal/whole seconds, fractional ms, zero/overflow/malformed limits, missing/duplicate labels | checked positive limits; independent unparsed warnings; duplicate labels fail markers |
| SI-42.04 | interactive link/label, other tags, interactive prose, tolerance/multiple hints | exact tag controls kind; skipped samples without no_samples; prose hints only |
| SI-42.05 | entities/NBSP, leading pre newline, CRLF/CR/br, empty sides, existing blank lines | exact §7 UTF-8 sample bytes, no repeated sample pairs |
| SI-42.06 | missing/duplicate input/output/pre, 64/65 examples, outside-body examples | pairing or too_many_samples failure; 64 ordered pairs; outside examples ignored |
| SI-42.07 | 404, challenge, login/other-problem/offsite redirects, same-identity redirect | not_found/challenge/auth_required/unrecognized/network; refused targets never requested |
| SI-42.08 | HTTP, optional slash, query/fragment, native boundaries, list/slug/index/contest paths, submit | stable identity/key/layout; unsupported before sends; validated display-only submit URL |
| SI-42.09 | TLS GET/cache, offline miss, exhausted budget, CLI publication/status/fsck/layout migration, saved HTML, courtesy and fixture delivery | shared pipeline, standard I/O, one request or zero offline/saved; 2 s/concurrency 1; verified EOJ SAN; 43 private harness adapters; 44 smoke wire hosts, full corpus 56/58 requests, rotation within 24 |

### 10.43 NTHU Online Judge

Synthetic corpus: `tests/fixtures/sites/nthu/`, generated by
`scripts/nthu_fixtures.py`, independently checked by
`scripts/test_nthu_fixtures.py`, replayed through `sites::fixtures`.
`http::conformance::fetch::nthu` covers TLS, redirects and cache/budgets;
`tests/cli_fetch/nthu.rs` and `from_html.rs` cover durable publication.

| SI row | Fixture / check | Expected |
|---|---|---|
| SI-43.01 | ordinary, NBSP suffix, Unicode/empty/long/byte-boundary title, wrong number/prefix, missing/duplicate title | stripped collapsed title; title warning; bad markers refused |
| SI-43.02 | distinct case rows, empty table, malformed time/memory, zero, fractional ms, overflow, missing/duplicate modal | independent maxima in ms/bytes; unavailable field warnings; missing modal unrecognized{markers} |
| SI-43.03 | Partial Judge Code/Header with missing sample marker | unsupported{kind} before sample parsing; no publication |
| SI-43.04 | entities, opening LF, CR/CRLF, final LF, several cases in one textarea | one exact canonical sample pair |
| SI-43.05 | both empty, one empty, missing/duplicate/wrong-tag textareas | no_samples; parser_failure{pairing}; unrecognized{markers} |
| SI-43.06 | tolerance/multiple answers in Description/Input/Output; same text in Tags/samples | shared hints only for prose sections |
| SI-43.07 | 404, login redirect, other identity, offsite redirect | not_found; auth_required; unrecognized{redirect}; network{redirect_offsite}, no target request |
| SI-43.08 | contest/partial/list/other paths, invalid ids/host, input without slash, HTTP/query/fragment | zero-request refusals or one canonical HTTPS GET |
| SI-43.09 | TLS SAN, permit, cache/offline miss, exhausted budget, CLI status/fsck/layout and saved HTML | standard I/O; 2 s/concurrency 1; shared pipeline; no saved-page HTTP state |
| SI-43.10 | fixture regeneration/private builder/harness, guide and smoke rotation | byte exact UTF-8; 45 harness adapters; 44 smoke hosts, full corpus 56/58 requests, three-week rotation, each group ≤24 |


### 10.44 Dotcpp (C语言网)

Synthetic cases from `scripts/dotcpp_fixtures.py` run through the shared site
replay/private harness. `scripts/test_dotcpp_fixtures.py` independently checks
sample bytes, request counts, reproducibility and private fixture delivery.
`http::conformance::fetch::dotcpp` covers TLS/cache/budget behavior and
`tests/cli_fetch/dotcpp.rs` covers publication. Rust compilation/tests are
left to CI for this change; no local Rust build/test/clippy is run.

| ID | Case | Expected |
|---|---|---|
| SI-44.01 | ordinary CRLF with no final LF, two distinct pairs, literal 无 input, entities/spaces | one canonical GET; §7 bytes; literal placeholder preserved |
| SI-44.02 | bracket/collapsed/empty/long title, number mismatch, duplicate title | stripped requested prefix, tags retained; title_unparsed or unrecognized{markers} |
| SI-44.03 | decimal/fast/zero/sub-ms/overflow time, malformed `1 秒`/`128M`, missing spans, duplicate labels, language title attributes | checked positive limits; independent limits_unparsed warnings; duplicate → unrecognized{markers}; attributes ignored |
| SI-44.04 | 200 unknown-id notice and other notice; missing panel/body; shared challenge | not_found, unrecognized{markers}, or shared challenge handling |
| SI-44.05 | output first, input only, double input, missing/duplicate pre; zero and 64/65 distinct pairs | pairing failure, no_samples, exact order, too_many_samples |
| SI-44.06 | sidebar sample/limit elements; English tolerance/multiple-answer prose | sidebar ignored; shared hints; batch and standard I/O |
| SI-44.07 | www/apex HTTP, query/fragment, native boundaries, contest and robots-disallowed/other paths, login/query/other-id redirects | canonical query-free HTTPS; zero unsupported requests; auth_required or unrecognized before following |
| SI-44.08 | verified TLS GET/cache/offline, exhausted budget/offline miss, edge cookie; CLI publication/status/fsck, both layouts/migrations and saved HTML | shared cache/budgets, exact bytes, no cookie sent, zero offline/saved requests, stable identity/key; submit unavailable |
| SI-44.09 | fixture regeneration/private builder/harness, TLS SAN/permit routing, docs lists and smoke rotation | byte exact UTF-8; 45 harness adapters; 2 s/concurrency 1; 44 smoke hosts, full corpus 56/58 requests for one/two Library Checker examples, three-week groups ≤24 |

### 10.45 HUSC

The synthetic corpus is `tests/fixtures/sites/husc/` (§8.41). Python checks
regeneration, independent canonical sample extraction, zero/one exchange
bounds, archive delivery and registry/count consistency. Rust fixtures and
conformance tests exercise the real parser and shared pipeline.

| Row | Test | Required result |
|---|---|---|
| SI-45.01 | schemes, query/fragment/trailing slash; native bounds; exact host; contest and descendants; PDF/pdfdata/submit/list/user/API paths; uppercase/hyphen/over-long codes | stable `husc:<code>`/`husc-<code>` and canonical HTTPS GET; unsupported paths make zero requests |
| SI-45.02 | verified TLS GET, HTTP 404, login prefix and other-problem redirect, shared challenge, 199-request boundary and exhausted budget, cache/offline miss | 2 s/concurrency 1, HUSC SAN; one request or zero offline; shared failure classes |
| SI-45.03 | title whitespace, UTF-8 byte bounds, missing/duplicate markers; PDF viewer in script, attribute or comment, and text-plus-PDF | title warnings, unrecognized markers or one-exchange statement_attachment; PDF never requested |
| SI-45.04 | Vietnamese/English labels; 3,0 s / 3.0 s / 1.5 s / 1s; 256 MB / 512M / K / KB / G / GB; missing, malformed, zero, fractional-ms, overflow and duplicate limits | checked exact limits; per-field warnings; duplicates unrecognized |
| SI-45.05 | interactive phrase, tolerance and multiple-answer prose; CLI publication/status/fsck, both layouts/migrations and saved page | samples skipped for interactive; shared hints; standard I/O; stable metadata, exact samples, zero offline/saved requests |
| SI-45.06 | ordinary two numbered pairs, unnumbered, nested-pre-inside-head, missing pre/head/h5, wrong number, mixed numbering, output first, two inputs, dangling input; zero and 64/65 distinct pairs; canonical bytes | exact §7 bytes and order; pairing failure; no_samples; too_many_samples |
| SI-45.07 | fixture regeneration/private builder/harness, TLS profile, docs tables and smoke rotation | explicit UTF-8, byte exact fixtures; 45 harness adapters; 44 smoke wire hosts, full corpus 56/58 requests for one/two Library Checker examples; groups ≤24 |

### 10.46 Algotester

Synthetic cases are in `tests/fixtures/sites/algotester/` (§8.42); TLS/cache
conformance and CLI publication use the shared HTTP test hooks.

| ID | Input / condition | Required result |
|---|---|---|
| SI-46.01 | file/editor forms, no language, `/en/`, `/uk/`, another two-letter language, HTTP/query/fragment/trailing slash; native bounds and contest forms | stable identity/key/layout; one canonical `/en/` GET; contest_no_parser or invalid URL with zero requests |
| SI-46.02 | verified TLS GET, 404, login path at root or after language prefix, other-id/offsite and same-identity redirects; challenge before not-found | shared failures, refused targets never requested; same identity follows §3.2; 2 s/concurrency 1 |
| SI-46.03 | unknown-id notice and collapsed variants; no markers; missing/duplicate statement/title; empty/1024-byte/overlong title; outside title | not_found only without statement, unrecognized markers, title_unparsed or retained title |
| SI-46.04 | 1.5 sec., 512 MiB; MB/KiB; first matching i, missing/malformed line, bad/zero/negative/sub-ms/overflow fields | exact 1500 ms and 536870912 bytes; independent unavailable limits and warnings |
| SI-46.05 | interactive phrase and malformed samples, tolerance/multiple-answer prose, same phrases only in sample cells | interactive skip; shared hint warnings only from statement prose; standard I/O |
| SI-46.06 | two ordinary rows with CRLF entities; descendant spans/entities/br, CR/LF, blank lines, empty output; missing/duplicate cell or mismatched/empty suffix; no/duplicate/empty table; 64/65 distinct pairs | exact ordered §7 bytes; pairing/unrecognized failures; no_samples; 64 accepted / too_many_samples |
| SI-46.07 | fixture regeneration/private builder and harness, TLS SAN, smoke rotation, saved HTML, CLI fetch/offline/status/fsck and layout migration, submit display | byte exact UTF-8; 45 harness adapters; 44 smoke wire hosts, full corpus 56/58 requests for one/two Library Checker examples; each three-week group ≤24; zero offline/saved requests; canonical submit URL |

### 10.47 Informatics

Synthetic cases run in `sites::fixtures`; transport/storage conformance is
in `http::conformance::fetch::informatics`, with body caps in `fetch::c34`.
`tests/cli_fetch/informatics.rs` covers API provenance, publication, offline
refetch, status/fsck and layout migration; `cli_fetch/from_html.rs` covers
saved-page refusal. `scripts/test_informatics_fixtures.py` checks UTF-8
reproducibility, independent sample bytes and private fixture delivery.

| Row | Fixture / action | Required observation |
|---|---|---|
| SI-47.01 | view.php and view3.php with extra id, identity bounds and duplicate chapterid; key/layout inverses; submit | same identity and canonical URL; only API requested; display-only submit URL |
| SI-47.02 | verified TLS GET, 199-request boundary, offline hit/miss, login/Moodle/other-id redirect, challenge, body cap; cross-process permits | API cache key and provenance, canonical stored URL; shared failures without target sends; 10 s/concurrency 1 |
| SI-47.03 | ordinary two samples, collapsed Unicode/empty/1024-byte/overlong title; non-JSON, id mismatch, error object, 404 | title or title_unparsed; unrecognized{markers} or not_found; no publication on failure |
| SI-47.04 | no limits, independently absent keys, negative/string/null/zero/overflow/fractional values, 1.001 s and sub-ms | absent fields have no warning; independent limits_unparsed for invalid fields; 1001 ms; no arbitrary rounding |
| SI-47.05 | output-only without samples, ordinary batch, Russian content and English hints | output_only or batch; no_samples omitted for output-only; standard I/O; shared hint warnings |
| SI-47.06 | empty/missing sample HTML, missing/duplicate side/pre, entities/NBSP/CRLF/br/empty pre, 64/65 distinct pairs | no_samples; pairing failure; exact §7 bytes; ordered pairs or too_many_samples |
| SI-47.07 | fixture regeneration/private builder and harness, TLS SAN, guide/storage/CLI lists, smoke rotation, --from-html | explicit UTF-8; 45 harness adapters; 44 smoke wire hosts; full corpus 56/58 requests with one/two Library Checker examples; each three-week group ≤24; unsupported{from_html} without HTTP state |

### 10.48 HackerEarth practice

Synthetic replays in `tests/fixtures/sites/hackerearth/` cover §8.44. The
HTTP conformance and CLI tests also exercise TLS, cache and publication.

| ID | Input / condition | Required result |
|---|---|---|
| SI-48.01 | legacy/practice forms, both hosts/schemes, query/fragment; challenge problems and contest forms | stable native/key/canonical URL; one legacy logical GET; challenges no_parser and contests contest_no_parser with zero requests |
| SI-48.02 | legacy 307 to changing category segments; different slug/k; 301/302/307/308 to /practice/; login path/query; 404 | same k/slug followed and final provenance retained; others refused after one request as redirect/not_found/auth_required |
| SI-48.03 | unique/absent/duplicate prose + prose-sm; first preceding h1, later h1, empty/missing/oversized title; misleading RSC | exact statement recognition; first problem title; title_unparsed outside bounds; scripts ignored |
| SI-48.04 | decimal s/sec, integer MB; missing/malformed/duplicate/zero/sub-ms/overflow limits | exact independent limits and availability/warnings |
| SI-48.05 | Input Format/Input, colon inside/outside strong, mathjax delimited/plain; English tolerance/multiple/interactive; approximate | label-independent prose; hints only from statement; approximate hint once; interactive skips malformed samples |
| SI-48.06 | one/two distinct pairs, Examples/Example, CRLF/entities, no heading, zero boxes, output first, missing label/output, 64/65 pairs, sample explanation | ordered §7 bytes; no_samples; pairing failure; 64 accepted/65 too_many_samples; explanation ignored |
| SI-48.07 | fixture regeneration/private packaging/harness, TLS SAN, courtesy, CLI fetch/offline/status/fsck/layout, saved HTML, submit, guide/storage lists, smoke rotation | explicit UTF-8 and byte exact fixtures; 45 harness adapters; 2 s/concurrency 1; zero offline/saved requests; canonical submit display; 44 smoke hosts, 56/58 corpus requests, groups ≤24 |

## 11. Amendments to other documents

Applied in the configuration contract (§11.1 rows, config §1.1), the
report contract (§11.2, report §§5, 6.1) and the storage contract (§11.3:
S §3 HTTP cache, S §2.1 native-id grammars). The optional S §5.8.10
`page_sha256` field and the design items of §11.3 are not applied (the
latter belong to the design ratification).

### 11.1 Configuration (config §1.1)

| Key | Type | Layers | Notes |
|---|---|---|---|
| `sites.atcoder.language` | `"en"` or `"ja"` | 1, 2 | default `"en"`; §8.4 |
| `http.offline` | boolean | 1, 2 | default `false`; `--offline` sets it for one invocation; §6 |
| `http.cache_dir` | absolute path string | 1 | permit directory base (§4.1); `CPF_CACHE_DIR` wins. Not layer 2: a workspace value would split the per-host permit between workspaces |

### 11.2 Report and exit statuses

- Exit: every class of §8.3 → failure class `site`, exit 12 (report
  §5.1, §5.2, `../commands.md`); cancellation → report §5.3.
- Szkopuł `statement_language{en}` uses FetchNote kind `statement_language`,
  detail `en`, with null ordinal/test. `statement_pdf` and `samples_unparsed`
  use their own kinds and null detail (report §6.1 FetchNote).
- **`fetch` document** (schema 4, report §6.1, which types it): `schema`,
  `document = "fetch"`, `selection` (`kind`, `identity`, `url`, member count),
  `problems[]` (`identity`, storage status `outcome`, `failure` with
  `class`, `reason`, `http_status`, `retry_at` when present, `provenance`
  of §8.1, `warnings`, the storage findings, `txn`, `placeholder`
  (storage §5.8.15 state or null), optional `io` (`input`, `output`, null for
  standard; omitted on failures/placeholders), and optional
  `checker = "checker.cpp"` for Library Checker or
  `attachment = "attachments.zip"` for oj.uz), `network`
  (`wire_requests`, `connection_attempts`, `redirects`, `retries`,
  `revalidated`, `offline`,
  `elapsed_ms`, `budget_requests = 200`, `budget_seconds = 900`).

### 11.3 Storage and design

- Storage §3: `.cpforge/cache/http/` is the disposable HTTP cache of §6
  (within the reserved `cache/` tree).
- Storage §2.1: the native-id grammars of §8.4, §8.5, §8.7, §8.8, §8.9, §8.10, §8.11, §8.12, §8.13, §8.14, §8.15, §8.16, §8.17, §8.18, §8.19, §8.20, §8.21, §8.22, §8.23, §8.24 and §8.25.
- Storage §5.8.10: saved-page history keeps `body_sha256` (§8.31). For
  online/cache history, a future `page_sha256` field in `[history]` could
  also make the raw-response hash durable (design §6.3
  "raw response provenance kept separately"); without it the hash is in
  the `fetch` document and the disposable cache only.
- Design §7: the failure classes of §8.3, `no_samples` as a warning,
  the fixture tiers of §9.1; design §6.3: the extraction algorithm
  of §7 including the final-LF rule; design §10: private excerpts through
  the bundle.

### 10.49 Quera

Synthetic corpus: `tests/fixtures/sites/quera/`; regeneration and packaging
checks run offline. Rust parser, transport and CLI tests use the shared harness.

| Row | Case | Expected |
|---|---|---|
| SI-49.01 | apex/www, HTTP upgrade, trailing slash; native boundaries; contest and robots paths; submit and layout/inverse | canonical one GET; stable identity/key; rejected paths send nothing; canonical submit display |
| SI-49.02 | missing/duplicate script, malformed JSON, missing/mismatched pk; zip-only with broken sample markup | markers/metadata failures; unsupported kind before samples and cache publication |
| SI-49.03 | CRLF description, Persian/Arabic-Indic/ASCII digits, decimal point variants, all list markers; missing/malformed/duplicate/zero/overflow limits; title availability and English hints | exact ms and binary MB; independent field warnings; collapsed title; shared hints |
| SI-49.04 | two numbered pairs, single unnumbered, mismatched labels, tilde/info fences, raw whitespace/entities/Unicode, headings inside code, no samples, pairing failures, 64/65 pairs | ordered exact LF samples; has_sample_test ignored; no_samples/pairing/too_many_samples |
| SI-49.05 | HTTP 404 app-router, accounts redirect, challenge; TLS GET, caps/budget, cache eviction/offline, CLI status/fsck/both layouts and migrations, saved HTML, packaging/reproducibility, SAN/permit and smoke rotation | shared failure precedence and transport; zero offline/saved requests; 2 s/concurrency 1; 45 harness adapters, 44 smoke hosts, 56/58 corpus requests, groups ≤24 |

### 10.50 KOI Study

Synthetic replays cover §8.46. Python checks regeneration, independent JSON
sample extraction, UTF-8 bytes, private packaging and registrations. Rust
fixtures, TLS conformance and CLI tests exercise the shared pipeline.

| Row | Case / action | Required result |
|---|---|---|
| SI-50.01 | schemes/www/reordered query/fragment; native bounds; repeated/missing NO; listing/contest/other paths; key/layout inverses; submit | canonical apex HTTPS URL; query retained; stable identity/key/layout; unsupported paths send nothing; display-only submit URL |
| SI-50.02 | TLS GET and host; 71-byte HTTP 403, 36-byte 200 notice, unrecognized page, login/other-id/offsite redirect, shared challenge; last/exhausted budget and offline miss | one canonical request; auth_required/not_found/unrecognized/challenge; refused redirects never requested; zero sends at budget/offline miss |
| SI-50.03 | inline/empty/long/duplicate/missing title; missing/duplicate script, invalid JSON, absent/non-string fields; English hints in prose versus samples | collapsed title/title_unparsed; unrecognized{markers}; hints only from prose; batch and explicit standard I/O |
| SI-50.04 | ordinary/compact/missing/malformed/zero/overflow limits | exact integer ms and binary MB; independent field warnings where syntax permits |
| SI-50.05 | one/two distinct pairs, trailing/between explanations, literal 없음, CRLF/CR, exact whitespace/blank lines/empty blocks, empty ex, output first, double/dangling input, 64/65 pairs | ordered exact LF samples; no_samples/pairing/too_many_samples; explanations ignored |
| SI-50.06 | CLI fetch/offline by key and identity/status/fsck/both layouts and migrations; saved HTML; query cache separation; permit/TLS/fixtures/docs/smoke | zero offline/saved requests; shared storage and transport; 2 s/concurrency 1; 45 harness adapters, 44 smoke hosts, 56/58 corpus requests, groups ≤24 |

### 10.51 Jutge

Synthetic replays cover §8.47 through `sites::fixtures`; Python checks
regeneration, independent horizontal-view byte extraction and private
packaging. TLS/cache/budget tests are in `http::conformance::fetch::jutge`;
CLI tests cover publication, translations, status/fsck/layout and saved HTML.

| Row | Case / action | Required result |
|---|---|---|
| SI-51.01 | apex/www, HTTP upgrade, query/fragment/trailing slash; all six languages; bare identity; key/layout inverses; language change and identity/key offline refetch; submit | canonical one GET retains language; default en for new bare reference; stable identity/directory; later ca URL stored and reused; display-only submit URL |
| SI-51.02 | G and X/unseen families; pdf, zip, invalid language/id/other paths; competitions | unsupported{kind}, unsupported{url}, unsupported{contest_no_parser} before any request |
| SI-51.03 | HTTP 200 Wrong URL, no markers, HTTP 404, challenge precedence, login/other-id/pdf/offsite and same-identity redirects | not_found/unrecognized{markers}/challenge/auth_required; refused target never requested; §3.2 same-identity hop follows |
| SI-51.04 | collapsed Unicode/empty/1024-byte/overlong title; missing/duplicate small or id mismatch; missing/duplicate statement/title; MathML rendered hints versus x-tex annotations, formula order, prose versus sample hints | title or title_unparsed; unrecognized{markers}; rendered math ignored, TeX retained in order; shared hints only for statement; both limits unavailable without warnings, batch and standard I/O |
| SI-51.05 | two distinct samples in both views; missing horizontal/output, extra pre/view; no panel/items; 64/65 pairs; entities, edge spaces/tabs, CRLF and empty pre | horizontal samples counted once; exact §7 bytes; pairing/no_samples/too_many_samples |
| SI-51.06 | verified apex TLS GET; distinct translation cache keys; empty offline cache/exhausted invocation budget; CLI cache, fsck/status, both layouts/migrations and saved HTML; courtesy, SAN, fixtures/guide/storage/CLI registrations and smoke rotation | shared transport/storage, no build helpers; zero offline/saved requests; 2 s/concurrency 1; 45 harness adapters, 44 wire hosts, 56/58 corpus requests; each three-week group ≤24 |

### 10.52 HackerRank practice

Synthetic edge replays cover §8.48; real hand-saved pages remain private.

| ID | Input / condition | Required result |
|---|---|---|
| SI-52.01 | both hosts/schemes, optional problem/slash, master alias, contest challenges and list forms, grammar/key/layout round trips | practice canonical URL and native unchanged; contests no_parser, lists contest_no_parser before sends |
| SI-52.02 | verified TLS GET, cache/offline miss, exhausted budget, login redirects, 404, REST/download/other-problem redirects; shared permits | one canonical request; refused targets unsent; 2 s/concurrency 1; correct failure classes |
| SI-52.03 | missing/duplicate initialData, invalid percent/UTF-8/JSON, another slug, empty map plus pagenotfound-page | unrecognized{markers}, or not_found for marked missing key |
| SI-52.04 | title bounds, missing limits, four statement fields, SVG body text, shared hints, interactive phrase | title_unparsed as needed; no limit warnings; hints only from statement fields; interactive samples skipped |
| SI-52.05 | Pygments pre, numbered pairs, statement examples, missing/multiple pre/sides, 64/65 pairs, empty samples | exact §7 bytes and ordered pairs; pairing/too_many_samples failures; no_samples for no blocks |
| SI-52.06 | STDIN/Function table with single spaces in values, whole lines without a separator, assignment inputs | exact STDIN column; assignment case zero samples plus samples_unparsed and no_samples; outputs unchanged |
| SI-52.07 | reproducible UTF-8 fixtures, packaging/harness count, SAN, CLI cache/status/fsck/layout/migration, saved HTML, submit, guide/storage lists | 45 harness adapters; zero offline/saved sends; canonical submit URL; HackerRank absent from live smoke |

### 10.53 Toph

Synthetic edge replays cover §8.49. Real hand-saved pages stay private.

| ID | Input / condition | Required result |
|---|---|---|
| SI-53.01 | schemes/www/trailing slash/.html/statement query; slug and key bounds; contest aliases; robots and unknown paths; layout inverses/submit | canonical apex one GET; stable problem/contest namespace identities; unsupported paths send nothing; canonical submit display |
| SI-53.02 | verified TLS GET, cache/offline eviction, last/exhausted budget, login/other-problem/same-identity redirect, 404 | shared failures and hop policy; refused targets unsent; 2 s/concurrency 1 |
| SI-53.03 | required view, malformed/missing limits, 3 s and 512MB, binary units, title bounds, ignored factors | markers failure or independent field warnings; exact ms/bytes, explicit standard I/O |
| SI-53.04 | unclosed paragraphs, KaTeX annotation versus rendered hints, prose versus sample notes, interactive phrase, exact sample whitespace/entities/UTF-8/CRLF, mismatched IDs and 64/65 pairs | shared hints and interactive skip; §7 bytes; pairing/no_samples/too_many_samples |
| SI-53.05 | three labelled tasks with line break, bad labels, foreign links, duplicates, next-page link, absent/empty table/title; 51-member bound and --only | ordered members; label/member/duplicate/too_many before publication; valid empty contest; shared selection rules |
| SI-53.06 | CLI problem/contest cache/refetch/status/fsck/both layouts and migrations, saved HTML, reproducible UTF-8 fixtures, private packaging/count, permit/SAN, guide/storage/CLI registrations | zero offline/saved sends; 45 harness adapters; regenerated DER; Toph absent from unchanged live smoke |

### 10.54 MCPT

Public cases are synthetic error/identity edges only (§8.50), reproducible with
`scripts/mcpt_fixtures.py`; real hand-saved pages remain private. All parsing
rules are already covered by the DMOJ and laptrinhonline suites (§10.15, §10.38).

| ID | Case | Expected |
|---|---|---|
| SI-54.01 | schemes/apex/www, ignored slash/query/fragment, digit-leading and 32-byte code, identity/key/layout inverses, submit | one canonical apex HTTPS GET; exact spelling, no contest identity; validated display-only submit URL |
| SI-54.02 | contest and descendants, bare contest, unsupported DMOJ paths, empty/uppercase/punctuation and 33-byte codes, wrong port/subdomain | contest_no_parser or url; zero requests |
| SI-54.03 | verified apex TLS GET, cache/offline miss, exhausted invocation budget, login/other-problem redirects, 404 and Cloudflare title; courtesy/process/body budgets | shared classification, refused targets unsent; 2 s/concurrency 1 |
| SI-54.04 | comments reuse content-description with misleading samples and interactive hint; h4 numbered headings and pre > code | unique direct-child statement, batch/standard I/O; exact statement samples only; unchanged shared profiles |
| SI-54.05 | --from-html empty-host canonical and og:url, absent canonical with valid matching/mismatching OG, valid canonical precedence/mismatch | malformed hosts absent; valid mismatches unrecognized{redirect}; zero saved-page HTTP state |
| SI-54.06 | CLI cache/offline by key and identity/status/fsck/both layouts/migration, saved HTML, UTF-8 fixture rebuild/private packaging/count, permit/SAN, CLI/guide/storage lists, smoke exclusion | 45 harness adapters; regenerated DER; MCPT absent from unchanged 44-host smoke corpus, 56/58 requests with every three-week group ≤24 |

### 10.55 MatCom Online Grader

Public synthetic edge fixtures run through `sites::fixtures`; parser boundaries
are in `sites::matcom::tests`, TLS/cache/budgets in
`http::conformance::fetch::matcom`, and CLI/storage in
`tests/cli_fetch/matcom.rs`. Real-page cases remain private.

| ID | Input / variation | Required result |
|---|---|---|
| SI-55.01 | schemes/www, missing/wrong/listed slug, bare identity, ID/slug boundaries, contest aliases, key/layout inverses, submit | apex HTTPS GET retains slug; default problem; stable ID-only identity; display-only submit; invalid paths send nothing |
| SI-55.02 | verified TLS GET, 404 stub, both login redirects, other ID and same-ID slug hop, last/exhausted/shared budget, offline hit/eviction | shared failure and redirect precedence; refused targets unsent; cache keyed by slug URL; 2 s/concurrency 1 |
| SI-55.03 | unique/missing/duplicate body/tests, title prefix and bounds; first g++/fallback first line, empty/missing/malformed tooltip, decimal/sub-ms/MB/MiB | markers/title warnings; batch and explicit standard I/O; exact whole ms and binary memory; no warnings for unavailable old limits |
| SI-55.04 | MathJax rendered hints versus TeX; exact Unicode/entities/CRLF/br/empty sample; copy/overflow decoration; missing/duplicate side/text; 0/64/65 samples | shared hints from statement only; ordered §7 bytes; no_samples/pairing/too_many_samples |
| SI-55.05 | out-of-ID-order labels, bad label, foreign/missing member, duplicate label/ID with different slugs, missing/duplicate/empty table and title, 10 000/10 001, --only and 51 members | table order and listed URLs; parser failures before publication; valid empty contest; shared selection bounds |
| SI-55.06 | CLI cache/refetch by identity/key, changed-slug metadata, status/fsck/both layouts and migration, contest selection/refetch, saved HTML, UTF-8 reproducibility/private packaging/count, permit/SAN/docs/CLI lists | stored URL reused; zero offline/saved requests; 45 harness adapters; regenerated DER; no MatCom live smoke entry |


## 12. Public contest listings and the long-lived index (W4d)

`cpf contests codeforces|atcoder` uses one common contest-entry shape and a
per-site `ContestSource`. Listing, sorting, query evaluation and report encoding
must not depend on site parsing. It works outside a workspace and writes only
under the user cache base resolved by §4.1. `--gym` is Codeforces-only. Unsupported
sites are `unsupported{contest_list}`, usage exit 2, with both supported names.

### 12.1 Sources

All source requests are plain HTTPS GETs through the shared dispatcher, host
permit, courtesy spacing, invocation budgets and ordered outcome/challenge
tables. No browser, script execution, login or extra per-contest requests.
Index freshness governs whether to request; refreshes bypass HTTP body freshness.
The current implementation uses the dispatcher directly and does not store a
second response-body cache for listings.

| Site/kind | Current endpoint | Archive |
| --- | --- | --- |
| Codeforces contest | `https://codeforces.com/api/contest.list?gym=false` | none; current API includes ended entries |
| Codeforces public Gym | `https://codeforces.com/api/contest.list?gym=true` | none |
| AtCoder contest | `https://atcoder.jp/contests/` | `https://atcoder.jp/contests/archive?page=N`, 50 rows per ordinary page |

Codeforces uses its existing spacing. **Only `api/contest.list` increases both
wire and decoded body caps from the shared 8 MiB to 16 MiB**, for large Gym
responses. All other endpoints retain their caps. Require API `status: "OK"`
and `result` array. Other status is `parser_failure{metadata}`; include at most
200 characters of whitespace-collapsed, control-free API `comment` in the human
message. Malformed JSON, identities, phases or required row metadata have that
same failure. Map `BEFORE` to upcoming; `CODING`, `PENDING_SYSTEM_TEST`,
`SYSTEM_TEST` to running; `FINISHED` to ended. Use `name`, `durationSeconds`,
and optional `startTimeSeconds` (Unix seconds, converted to UTC; absent/null is
unknown). Ignore `type`, `relativeTimeSeconds`, `frozen` and extra Gym fields.
Use `codeforces:<id>` / `codeforces:gym<id>` with the existing numeric grammar,
URLs `/contest/<id>` / `/gym/<id>`, and `fetchable: true`.

AtCoder parses only tables in `div#contest-table-action` (running, optional),
`div#contest-table-upcoming` and `div#contest-table-recent` (ended). Ignore
permanent and daily tables entirely. Each direct `tbody > tr` must have at least
three `td`s. The first has exactly one `time.fixtime` containing
`YYYY-MM-DD HH:MM:SS+0900`; honor the numeric offset when converting to UTC.
The second has exactly one link beginning `/contests/`, whose contest slug
passes the existing AtCoder grammar. Collapse its text for the title. The third
contains `HH:MM`: hours can exceed 99, minutes must be 00–59, and the checked
seconds calculation must fit a nonnegative integer. Malformed rows are
`parser_failure{member}` with no row contents in the diagnostic. Emit
`atcoder:<slug>` and canonical `https://atcoder.jp/contests/<slug>/tasks`.
Upcoming is not fetchable; running/ended are fetchable. The existing challenge
and login marker tables run before parsing and before recording HTTP outcomes.

With `--past`, parse the archive's single `table > tbody` using the same row
rules, marking entries ended. No tbody or no rows means past the end. More than
one tbody or malformed rows is `parser_failure{member}`. Robots allows the
current-list and archive paths. Redirects must retain the exact requested
endpoint; login redirects are `auth_required`.

### 12.2 Index, refresh and concurrency

Store `<cache-base>/contests/<site>-<kind>.json`, schema 1, containing
`refreshed_at` (UTC or null), `archive_pages_done` (unique positive page numbers),
`archive_complete` (whether an empty terminal page was seen; defaults false),
and common entries without query scores. The index is the source of truth.
Ended entries are kept permanently and never replaced or fetched individually.
Merge by identity: insert unseen entries and replace only those not already
ended in the index. Current-list responses necessarily still include ended
metadata, which is ignored for existing ended identities.

`contests.refresh_hours` is a finite number ≥ 0 in user and workspace layers,
default 6. Refresh the current list when never fetched or strictly older than
the interval. Zero disables automatic current refresh, even on an empty index.
`--refresh` forces it; `--offline` / `http.offline` always forbids source requests
and writes. Offline with no entries is `offline_miss`, exit 12; an empty query
result from a nonempty index succeeds. Tests inject the clock into age decisions.

AtCoder `--past` resumes the first page not in `archive_pages_done`. A current
refresh starts at page 1 and stops at the first page adding no identity. An empty
page ends any walk and is recorded as done with `archive_complete=true`.
Once complete, fresh-index calls avoid archive requests. Save after each
successful page and current-list fetch, preserving progress if a later request
fails or the shared budget is exhausted. A subsequent fresh-index `--past` can
resume an incomplete scan. Archive requests alone do not change `refreshed_at`.

Write a unique temporary file in the index directory, sync it, then atomically
rename over the index. Readers see a whole old or new file. No index lock:
concurrent processes use last-writer-wins and may supersede one another's
additions; subsequent refreshes can rediscover them. No workspace lock or
workspace cache is involved. Report schema and error documents are in report
contract §6.1; plain table and query behavior are in the commands reference.
