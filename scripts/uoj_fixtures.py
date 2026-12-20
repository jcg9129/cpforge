#!/usr/bin/env python3
"""Rebuild synthetic UOJ replays without network access; archives use QOJ's writer."""
import hashlib
import json
from pathlib import Path

from qoj_fixtures import archive, exchange

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "sites" / "uoj"
URL = "https://uoj.ac/problem/1"
DOWNLOAD = "https://uoj.ac/download.php?type=problem&id=1"
CACHED = "https://uoj.ac/cached-downloads/" + "a" * 64 + "/" + "b" * 64
ARTICLE = r'''<article class="uoj-article"><p><strong>时间限制</strong>：$1\texttt{s}$</p>
<p><strong>空间限制</strong>：$256\texttt{MB}$</p><p>Compute a sum.</p></article>'''
PAGE = f'''<!doctype html><h1 class="page-header">#1. A + B Problem</h1>
<div id="tab-statement">{ARTICLE}</div>
<div id="tab-submit-answer"><form><div class="form-group" id="form-group-answer_answer"></div></form></div>
<a href="/download.php?type=problem&amp;id=1">样例数据下载</a>
<a href="/download/problem/1/attachment.zip">附件下载</a>'''


def case(name, *, page=PAGE, pairs=None, zip_body=None, method=0, redirect=False,
         failure=None, reason="", title="A + B Problem", time=1000, memory=268435456,
         warnings=(), exchanges=None, input_url=URL, samples=True):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = f'failure = {json.dumps(failure)}, reason = {json.dumps(reason)}'
    else:
        if pairs is None:
            # Distinct pairs across cases as well as within every archive.
            seed = int.from_bytes(hashlib.sha256(name.encode()).digest()[:4], "big")
            pairs = [(f"{seed} {seed + 1}\r\n", str(seed * 2 + 1))] if samples else []
        limits = []
        if time is not None:
            limits.append(f"time_ms = {time}")
        if memory is not None:
            limits.append(f"memory_bytes = {memory}")
        sample_text = ", ".join("{input = " + json.dumps(a) + ", answer = " + json.dumps(b) + "}"
                                for a, b in pairs)
        expect = (f'identity = "uoj:1", url = "{URL}", title = {json.dumps(title)}, kind = "batch", '
                  f'limits = {{{", ".join(limits)}}}, availability = {{title = true, kind = true, '
                  f'time_ms = {str(time is not None).lower()}, memory_bytes = {str(memory is not None).lower()}}}, '
                  f'warnings = {json.dumps(list(warnings))}, samples = [{sample_text}]')
        if zip_body is None and pairs:
            zip_body = archive([(f"sample{n}.{ext}", side.encode(), {"method": method})
                                for n, pair in enumerate(pairs, 1)
                                for ext, side in zip(("in", "ans"), pair)])
    if exchanges is None:
        exchanges = [exchange(URL, page.encode(), headers=[("Content-Type", "text/html; charset=utf-8")])]
        if zip_body is not None:
            if redirect:
                exchanges += [exchange(DOWNLOAD, b"", 302, [("Location", CACHED)]),
                              exchange(CACHED, zip_body, headers=[("Content-Type", "application/zip")])]
            else:
                exchanges += [exchange(DOWNLOAD, zip_body, headers=[("Content-Type", "application/zip")])]
    text = f'adapter = "uoj"\ninput = {json.dumps(input_url)}\nselection = "problem"\nexpect = {{{expect}}}\n'
    for i, (url, body, status, headers) in enumerate(exchanges):
        body_name = f"body-{i}.bin"
        (directory / body_name).write_bytes(body)
        text += (f'\n[[exchange]]\nurl = {json.dumps(url)}\nconditional = false\nstatus = {status}\n'
                 f'headers = {json.dumps(headers)}\nbody = "{body_name}"\nbody_encoding = "identity"\n')
    (directory / "case.toml").write_text(text, encoding="utf-8", newline="\n")


def main():
    case("ordinary", pairs=[("11 12\r\n", "23")])
    case("deflate", method=8)
    case("redirect", redirect=True)
    case("numeric-order", pairs=[("1\r", "2"), ("2\r\n", "4"), ("10", "20\n")],
         zip_body=archive([(f"nested/ex_{n}.{ext}", side)
                           for n, a, b in [(10, b"10", b"20\n"), (2, b"2\r\n", b"4"), (1, b"1\r", b"2")]
                           for ext, side in [("in", a), ("out", b)]]))
    case("empty-sides", pairs=[("", "empty"), ("nonempty", "")])
    for name, old, new, time, memory in [
        ("decimal-time", r"1\texttt{s}", r"0.125\texttt{s}", 125, 268435456),
        ("milliseconds", r"1\texttt{s}", r"250\texttt{ms}", 250, 268435456),
        ("decimal-milliseconds", r"1\texttt{s}", r"125.0\texttt{ms}", 125, 268435456),
        ("gigabytes", r"256\texttt{MB}", r"2\texttt{GB}", 1000, 2147483648),
        ("unparsed-time", r"1\texttt{s}", "one second", None, 268435456),
        ("fractional-ms", r"1\texttt{s}", r"0.0001\texttt{s}", None, 268435456),
        ("unparsed-memory", r"256\texttt{MB}", r"256\texttt{MiB}", 1000, None),
        ("decimal-memory", r"256\texttt{MB}", r"0.5\texttt{GB}", 1000, None),
        ("ascii-colon", "：$", ":$", None, None),
        ("plain-prose", r"$1\texttt{s}$", "1 s", None, 268435456),
        ("trailing-unit-punctuation", r"1\texttt{s}", r"1\texttt{s.}", None, 268435456),
        ("trailing-decimal", r"1\texttt{s}", r"1.\texttt{s}", None, 268435456),
    ]:
        warnings = (["limits_unparsed{time_ms}"] if time is None else []) + (["limits_unparsed{memory_bytes}"] if memory is None else [])
        case(name, page=PAGE.replace(old, new), time=time, memory=memory, warnings=warnings)
    unparsed = ["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"]
    pdf = '<iframe id="statements-pdf" src="/problem/1/statement.pdf"></iframe>'
    case("pdf", page=PAGE.replace(ARTICLE, pdf), time=None, memory=None, warnings=unparsed)
    case("pdf-empty-article", page=PAGE.replace(ARTICLE, '<article class="uoj-article"></article>' + pdf),
         time=None, memory=None, warnings=unparsed)
    case("limits-outside-article", page=PAGE.replace(ARTICLE, '<article class="uoj-article"></article>') + ARTICLE,
         time=None, memory=None, warnings=unparsed)
    case("duplicate-time", page=PAGE.replace('</article>', r'<p><strong>时间限制</strong>：$2\texttt{s}$</p></article>'),
         time=None, warnings=["limits_unparsed{time_ms}"])
    case("unparsed-limits", page=PAGE.replace(ARTICLE, '<article class="uoj-article">Time Limit: 1 s; Memory Limit: 256 MB</article>'),
         time=None, memory=None, warnings=unparsed)
    for name, title in [("title-mismatch", "#2. Different"), ("title-no-prefix", "Unnumbered")]:
        case(name, page=PAGE.replace("#1. A + B Problem", title), title=title)
    case("duplicate-placeholder", page=PAGE.replace('</form>', '<div class="form-group" id="form-group-answer_answer"></div></form>'))
    case("multi-file", page=PAGE.replace('</form>', '<div class="form-group" id="form-group-answer_config"></div></form>'), failure="unsupported", reason="kind")
    case("no-answer", page=PAGE.replace('id="form-group-answer_answer"', 'id="other"'), failure="unsupported", reason="kind")
    case("no-samples-link", page=PAGE.replace('/download.php?type=problem&amp;id=1', '/other'), samples=False, warnings=["no_samples"])
    case("duplicate-samples-link", page=PAGE + '<a href="/download.php?type=problem&amp;id=1">again</a>', samples=False, warnings=["no_samples"])
    case("no-pairs", zip_body=archive([("readme.txt", b"ignore")]), samples=False, warnings=["no_samples"])
    for marker in ("page-header", "tab-statement", "uoj-article"):
        case("missing-" + marker, page=PAGE.replace(marker, "other"), failure="unrecognized", reason="markers")
    for name, marker in [("title", '<h1 class="page-header">again</h1>'),
                         ("statement", '<div id="tab-statement"></div>')]:
        case("duplicate-" + name, page=PAGE + marker, failure="unrecognized", reason="markers")
    case("duplicate-article", page=PAGE.replace('</article>', '</article><article class="uoj-article"></article>'), failure="unrecognized", reason="markers")
    case("404", failure="not_found", exchanges=[exchange(URL, b"<title>404 - Universal Online Judge</title>", 404)])
    case("login", failure="auth_required", exchanges=[exchange(URL, b"", 302, [("Location", "/login?next=problem")])])
    case("challenge", failure="challenge", exchanges=[exchange(URL, b"<title>Just a moment...</title>", headers=[("cf-mitigated", "challenge")])])
    case("challenge-title", failure="challenge", exchanges=[exchange(URL, b"<title>Just a moment...</title>")])
    page_request = exchange(URL, PAGE.encode())
    for name, target, status in [("redirect-shape", "/download/problem/1/attachment.zip", 302),
                                 ("redirect-offsite", CACHED.replace("uoj.ac", "qoj.ac"), 302),
                                 ("redirect-status", CACHED, 301),
                                 ("redirect-query", CACHED + "?x=1", 302)]:
        case(name, failure="unrecognized", reason="redirect", exchanges=[page_request, exchange(DOWNLOAD, b"", status, [("Location", target)])])
    case("second-redirect", failure="unrecognized", reason="redirect", exchanges=[page_request, exchange(DOWNLOAD, b"", 302, [("Location", CACHED)]), exchange(CACHED, b"", 302, [("Location", CACHED)])])
    case("attachment-404", failure="parser_failure", reason="attachment", exchanges=[page_request, exchange(DOWNLOAD, b"missing", 404)])
    case("oversize-body", failure="unsupported", reason="attachment_too_large", exchanges=[page_request, exchange(DOWNLOAD, b"", headers=[("Content-Length", "33554433")])])
    for name, entries, failure, reason in [
        ("missing-partner", [("sample1.in", b"1")], "parser_failure", "pairing"),
        ("both-partners", [("sample1.in", b"1"), ("sample1.ans", b"2"), ("sample1.out", b"3")], "parser_failure", "pairing"),
        ("crc-mismatch", [("sample1.in", b"1", {"crc": 0}), ("sample1.ans", b"2")], "parser_failure", "attachment"),
        ("oversize-entry", [("sample1.in", b"bad", {"method": 8, "size": 8388609, "compressed": b"\xff"}), ("sample1.ans", b"2")], "unsupported", "sample_too_large"),
    ]:
        case(name, zip_body=archive(entries), failure=failure, reason=reason)
    case("not-zip", zip_body=b"not a ZIP", failure="parser_failure", reason="attachment")
    for name, url in [("leading-zero", "https://uoj.ac/problem/01"), ("zero", "https://uoj.ac/problem/0"),
                      ("eight-digits", "https://uoj.ac/problem/12345678"), ("www", "https://www.uoj.ac/problem/1"),
                      ("contest", "https://uoj.ac/contest/1"), ("statistics", URL + "/statistics"),
                      ("statement", URL + "/statement"), ("download", DOWNLOAD),
                      ("attachment", "https://uoj.ac/download/problem/1/attachment.zip"),
                      ("submission", "https://uoj.ac/submission/1"), ("hack", "https://uoj.ac/hack/1"),
                      ("login", "https://uoj.ac/login")]:
        case("unsupported-" + name, input_url=url, failure="unsupported", reason="url", exchanges=[])


if __name__ == "__main__":
    main()
