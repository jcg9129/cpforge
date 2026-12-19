"""Rebuild the synthetic Luogu embedded JSON fixtures; standard library only."""
import copy
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "sites" / "luogu"
BASE = {"template": "problem.show", "data": {"problem": {
    "pid": "P1001", "type": "P", "name": " Synthetic   Balance ",
    "samples": [["20 31\n", "51\n"]],
    "limits": {"time": [1000] * 10, "memory": [524288] * 10},
    "content": {"description": "", "formatO": "", "hint": ""},
}}}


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


def changed(field, value):
    data = copy.deepcopy(BASE)
    data["data"]["problem"][field] = value
    return data


def html(data):
    return ('<!doctype html><script id="lentille-context" type="application/json">\n'
            + json.dumps(data, ensure_ascii=False, indent=2) + '\n</script>\n')


def case(name, data=None, *, failure=None, reason=None, warnings=None, title="Synthetic Balance",
         time_ms=1000, memory_bytes=524288 * 1024, pairs=None, pid="P1001",
         status=200, headers=None, raw=None, url=None, wire=True, crlf=False, encoding="identity"):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = f"https://www.luogu.com.cn/problem/{pid}"
    if failure:
        expect = {"failure": failure}
        if reason is not None:
            expect["reason"] = reason
    else:
        limits = {}
        if time_ms is not None:
            limits["time_ms"] = time_ms
        if memory_bytes is not None:
            limits["memory_bytes"] = memory_bytes
        if pairs is None:
            pairs = [("20 31\n", "51\n")]
        assert len(pairs) == len(set(pairs)), "sample pairs must be distinct"
        expect = {"identity": f"luogu:{pid}", "url": canonical, "kind": "batch", "limits": limits,
                  "availability": {"title": title is not None, "kind": True,
                                   "time_ms": time_ms is not None, "memory_bytes": memory_bytes is not None},
                  "warnings": warnings or [], "samples": [{"input": a, "answer": b} for a, b in pairs]}
        if title is not None:
            expect["title"] = title
    text = f'adapter = "luogu"\ninput = {toml(url or canonical)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        body = raw if raw is not None else html(data if data is not None else BASE)
        body = body.encode("utf-8")
        if crlf:
            body = body.replace(b"\n", b"\r\n")
        (directory / "body-0.html").write_bytes(body)
        exchange = {"url": canonical, "conditional": False, "status": status,
                    "headers": headers or [["Content-Type", "text/html; charset=utf-8"]],
                    "body": "body-0.html", "body_encoding": encoding}
        text += "\n[[exchange]]\n" + "".join(f"{key} = {toml(value)}\n" for key, value in exchange.items())
    (directory / "case.toml").write_text(text, encoding="utf-8", newline="\n")


def main():
    case("ordinary")
    pairs = [("4 8\n", "12\n"), ("3 9\n", "12\n"), ("5 10\n", "15\n")]
    case("several-samples", changed("samples", pairs), pairs=pairs)
    for pid, kind in [("CF1A", "CF"), ("AT_abc300_a", "AT"), ("B2001", "B"),
                      ("SP1", "SP"), ("UVA100", "UVA"), ("AZ", "P"), ("A" + "a" * 31, "P")]:
        data = changed("pid", pid)
        data["data"]["problem"].update(type=kind, limits={"time": [1000], "memory": [256000]})
        label = "mirrored-cf" if pid == "CF1A" else "identity-" + pid
        case(label, data, pid=pid, memory_bytes=256000 * 1024)
    case("per-test-limits", changed("limits", {"time": [1000, 3500], "memory": [262144, 256000, 524288]}), time_ms=3500)
    case("missing-limits", {"template": "problem.show", "data": {"problem": {
        key: value for key, value in BASE["data"]["problem"].items() if key != "limits"}}},
         time_ms=None, memory_bytes=None, warnings=["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"])
    for field, output in [("time", "time_ms"), ("memory", "memory_bytes")]:
        for label, value in [("empty", []), ("missing", None), ("string", ["1000"]),
                             ("fraction", [1000.5]), ("float", [1000.0]), ("mixed", [1000, "2000"]),
                             ("zero", [0]), ("negative", [-1]), ("overflow", [2**63 - 1])]:
            data = copy.deepcopy(BASE)
            data["data"]["problem"]["limits"][field] = value
            case(f"limits-{field}-{label}", data, **{output: None}, warnings=[f"limits_unparsed{{{output}}}"])
    case("limits-boundaries", changed("limits", {"time": [2**53], "memory": [2**43]}), time_ms=2**53, memory_bytes=2**53)
    for status in [404, 403, 500]:
        case(f"error-template-{status}", {"template": "error", "status": status, "data": {"errorCode": "SYNTHETIC"}},
             failure="not_found" if status == 404 else "unrecognized", reason="" if status == 404 else "markers")
    case("http-404", raw="unrelated body", status=404, failure="not_found", reason="")
    case("pid-mismatch", changed("pid", "P1002"), failure="unrecognized", reason="redirect")
    case("pid-missing", changed("pid", None), failure="unrecognized", reason="redirect")
    for label, raw in [("two-contexts", html(BASE) + html(BASE)), ("zero-contexts", "<h1>Other page</h1>"),
                       ("wrong-type", html(BASE).replace('type="application/json"', 'type="text/plain"')),
                       ("unknown-template", html({"template": "other"})), ("missing-problem", html({"template": "problem.show"}))]:
        case(label, raw=raw, failure="unrecognized", reason="markers")
    case("malformed-json", raw='<script id="lentille-context" type="application/json">{</script>', failure="parser_failure", reason="metadata")
    for label, value in [("object", {}), ("null", None), ("string", "x"), ("short", [["x"]]),
                         ("long", [["x", "y", "z"]]), ("nonarray", ["xy"]),
                         ("number", [[1, "y"]]), ("missing-output", [["x", None]])]:
        case("samples-" + label, changed("samples", value), failure="parser_failure", reason="pairing")
    for count in [64, 65]:
        pairs = [(f"{i} 7\n", f"{i + 7}\n") for i in range(count)]
        case(f"samples-{count}", changed("samples", pairs), pairs=pairs,
             **({"failure": "parser_failure", "reason": "pairing"} if count > 64 else {}))
    case("samples-missing", {"template": "problem.show", "data": {"problem": {
        key: value for key, value in BASE["data"]["problem"].items() if key != "samples"}}},
         failure="parser_failure", reason="pairing")
    case("no-samples", changed("samples", []), pairs=[], warnings=["no_samples"])
    pairs = [("", ""), ("a\rb\r\n", "c\r"), ("汉字\u00a0&amp;<br>", "<tag>\n\n"), ("\nleading\n\n", "tail\n")]
    case("final-lf", changed("samples", pairs), pairs=[(a + "\n" if a and not a.endswith("\n") else a,
                                                        b + "\n" if b and not b.endswith("\n") else b) for a, b in pairs], crlf=True)
    for field in ["description", "formatO", "hint"]:
        case("chinese-hints-" + field, changed("content", {field: "绝对误差或相对误差；输出任意一组或任意一种。"}),
             warnings=["tolerance_hint", "multiple_answers_hint"])
    case("english-hints", changed("content", {"description": "Absolute error allowed.", "formatO": "Print any valid answer."}),
         warnings=["tolerance_hint", "multiple_answers_hint"])
    case("hints-outside-content", raw=html(BASE) + '<p>absolute error; print any</p>')
    case("interactive-text-stays-batch", changed("content", {"description": "This is an interactive problem."}))
    for label, value in [("empty", " \t "), ("long", "x" * 1025), ("missing", None)]:
        case("title-" + label, changed("name", value), title=None, warnings=["title_unparsed"])
    large = html(changed("content", {"description": "x" * 70000}))
    case("large-json", raw=large)
    case("gzip", raw=large, encoding="gzip", headers=[["Content-Type", "text/html"], ["Content-Encoding", "gzip"]])
    case("login-redirect", status=302, raw="", headers=[["Location", "/auth/login"]], failure="auth_required", reason="")
    case("redirect-record", status=302, raw="", headers=[["Location", "/record/1"]], failure="unrecognized", reason="redirect")
    case("challenge", raw="<title>Just a moment</title>", failure="challenge", reason="")
    case("challenge-header", headers=[["cf-mitigated", "challenge"]], failure="challenge", reason="")
    case("http-403", status=403, failure="challenge", reason="")
    case("http-401", status=401, failure="auth_required", reason="")
    case("http-429", status=429, headers=[["Retry-After", "120"]], failure="rate_limited", reason="")
    case("host-normalization", url="http://luogu.com.cn/problem/P1001/?x=1#submit")
    for index, url in enumerate([
        "https://www.luogu.com.cn/", "https://www.luogu.com.cn/problem/list", "https://www.luogu.com.cn/record/1",
        "https://www.luogu.com.cn/recordnew", "https://www.luogu.com.cn/paste/abc", "https://www.luogu.com.cn/auth/login",
        "https://www.luogu.com.cn/contest/1", "https://www.luogu.com.cn/problem/P1001/submit",
        "https://www.luogu.com.cn/problem/P", "https://www.luogu.com.cn/problem/p1001", "https://www.luogu.com.cn/problem/1A",
        "https://www.luogu.com.cn/problem/P-1", "https://www.luogu.com.cn/problem/A" + "a" * 32,
        "https://www.luogu.com.cn/problem/P%C3%A9", "https://other.luogu.com.cn/problem/P1001",
        "https://www.luogu.com.cn:444/problem/P1001", "https://user@www.luogu.com.cn/problem/P1001",
    ]):
        case(f"unsupported-{index:02}", url=url, wire=False, failure="unsupported")


if __name__ == "__main__":
    main()
