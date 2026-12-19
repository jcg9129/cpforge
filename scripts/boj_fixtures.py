"""Rebuild synthetic Baekjoon pages; standard library only, no network."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "sites" / "boj"
URL = "https://acmicpc.net/problem/1000"


def toml(value):
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, bool):
        return str(value).lower()
    if isinstance(value, int):
        return str(value)
    if isinstance(value, list):
        return "[" + ", ".join(map(toml, value)) + "]"
    return "{" + ", ".join(f"{key} = {toml(item)}" for key, item in value.items()) + "}"


def samples(pairs):
    return "".join(f'<pre class="sampledata" id="sample-{side}-{i}">{text}</pre>\n'
                   for i, pair in enumerate(pairs, 1)
                   for side, text in zip(("input", "output"), pair))


def page(*, labels="", pairs=None, time="2 초 ", memory="128 MB", swapped=False, info=True, title=" Synthetic   Sum "):
    headers, values = (["시간 제한", "메모리 제한"], [time, memory])
    if swapped:
        headers.reverse()
        values.reverse()
    table = ('<table id="problem-info"><thead><tr>'
             + "".join(f"<th>{text}</th>" for text in headers)
             + '</tr></thead><tbody><tr>' + "".join(f"<td>{text}</td>" for text in values)
             + '</tr></tbody></table>') if info else ""
    return ('<!doctype html><meta charset="utf-8"><span id="problem_title">' + title + '</span>\n'
            + table + labels + samples(pairs if pairs is not None else [("13 29\n", "42\n")]))


def label(kind, text):
    return f'<span class="problem-label problem-label-{kind}">{text}</span>'


def case(name, raw=None, *, failure=None, reason=None, warnings=None, pairs=None,
         time_ms=2000, memory_bytes=128 << 20, title="Synthetic Sum", kind="batch",
         status=200, headers=None, url=URL, wire=True):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = {"failure": failure}
        if reason is not None:
            expect["reason"] = reason
    else:
        pairs = pairs if pairs is not None else [("13 29\n", "42\n")]
        assert len(pairs) == len(set(pairs)), "sample pairs must be distinct"
        limits = {key: value for key, value in [("time_ms", time_ms), ("memory_bytes", memory_bytes)] if value is not None}
        expect = {"identity": "boj:1000", "url": URL, "kind": kind, "limits": limits,
                  "availability": {"title": title is not None, "kind": True,
                                   "time_ms": time_ms is not None, "memory_bytes": memory_bytes is not None},
                  "warnings": warnings or [], "samples": [{"input": a, "answer": b} for a, b in pairs]}
        if title is not None:
            expect["title"] = title
    record = f'adapter = "boj"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        (directory / "body-0.html").write_bytes((page() if raw is None else raw).encode("utf-8"))
        exchange = {"url": URL, "conditional": False, "status": status,
                    "headers": headers if headers is not None else [["Content-Type", "text/html; charset=utf-8"]],
                    "body": "body-0.html", "body_encoding": "identity"}
        record += "\n[[exchange]]\n" + "".join(f"{key} = {toml(value)}\n" for key, value in exchange.items())
    (directory / "case.toml").write_text(record, encoding="utf-8", newline="\n")


def main():
    case("ordinary")
    pairs = [("7 8\n", "15\n"), ("2 4\n", "6\n")]
    case("two-samples-spj", page(labels=label("multilang", "다국어") + label("spj", "스페셜 저지"), pairs=pairs),
         pairs=pairs, warnings=["multiple_answers_hint"])
    case("interactive", page(labels=label("interactive", "인터랙티브"), pairs=[("ignored", "ignored")]),
         kind="interactive", pairs=[], warnings=["interactive_samples_skipped"])
    for kind, text in [("func", "함수 구현"), ("submit", "출력만")]:
        case(kind, page(labels=label(kind, text)), failure="unsupported", reason="kind")
    case("decimal-note", page(time="0.75 초 (추가 시간 없음)"), time_ms=750)
    case("swapped-headers", page(swapped=True))
    case("missing-limits", page(info=False), time_ms=None, memory_bytes=None,
         warnings=["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"])
    for field in ["time", "memory"]:
        for name, value in [("invalid", "unknown"), ("zero", "0 초" if field == "time" else "0 MB")]:
            output = "time_ms" if field == "time" else "memory_bytes"
            case(f"{field}-{name}", page(**{field: value}), **{output: None}, warnings=[f"limits_unparsed{{{output}}}"])
    case("no-samples", page(pairs=[]), pairs=[], warnings=["no_samples"])
    canonical = [("A\rB\r\nC &amp;<br>D\u00a0 \n", "한글&#13;끝"), ("", "tail\n\n")]
    case("canonical-bytes", page(pairs=canonical), pairs=[("A\nB\nC &\nD  \n", "한글\n끝\n"), ("", "tail\n\n")])
    for count in [64, 65]:
        pairs = [(f"{i} 3\n", f"{i + 3}\n") for i in range(count)]
        case(f"samples-{count}", page(pairs=pairs), pairs=pairs,
             **({"failure": "parser_failure", "reason": "pairing"} if count > 64 else {}))
    base = page()
    for name, raw in [
        ("sample-gap", base.replace('sample-input-1', 'sample-input-2').replace('sample-output-1', 'sample-output-2')),
        ("missing-output", base.replace('sample-output-1', 'other')),
        ("missing-input", base.replace('sample-input-1', 'other')),
        ("duplicate-input", base + '<pre class="sampledata" id="sample-input-1">4</pre>'),
        ("leading-zero", base.replace('sample-input-1', 'sample-input-01')),
        ("bad-ordinal", base.replace('sample-input-1', 'sample-input-x')),
        ("missing-class", base.replace('class="sampledata"', 'class="other"')),
    ]:
        case(name, raw, failure="parser_failure", reason="pairing")
    case("http-404", "missing", status=404, failure="not_found", reason="")
    case("login-redirect", "", status=302, headers=[["Location", "/login"]], failure="auth_required", reason="")
    case("challenge", "<title>Just a moment</title>", failure="challenge", reason="")
    case("missing-title", "<p>Other page</p>", failure="unrecognized", reason="markers")
    case("empty-title", page(title=" "), title=None, warnings=["title_unparsed"])
    case("www-normalization", url="http://www.acmicpc.net/problem/1000?x=1#sample")
    for i, path in enumerate(["/", "/status", "/submit/1000", "/search", "/contest/problem/1", "/problem/status/1000",
                              "/login", "/problem/0", "/problem/01", "/problem/1000000", "/problem/-1",
                              "/problem/1/", "/problem/1/more", "/problem/한글"]):
        case(f"unsupported-{i:02}", url="https://acmicpc.net" + path, wire=False, failure="unsupported", reason="url")


if __name__ == "__main__":
    main()
