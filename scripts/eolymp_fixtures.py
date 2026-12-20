"""Rebuild synthetic Eolymp Flight and raw asset replays; standard library only."""
import copy
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent / "tests/fixtures/sites/eolymp"
URL = "https://eolymp.com/problems/73"
BASE = [
    {"id": "synthetic73", "number": 73, "title": " Synthetic   Pebbles ", "type": "PROGRAM", "language": "en"},
    {"type": "problem-constraints", "attr": {"cpu-limit-max": "1750", "cpu-limit-min": "700",
     "memory-limit-max": "402653184", "memory-limit-min": "104857600", "time-limit-max": "0", "time-limit-min": "0"}},
    {"type": "problem-examples", "children": []},
]
PAIR = (b"17 24\r\n", b"41")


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


def nodes(count=1):
    data = copy.deepcopy(BASE)
    data[2]["children"] = [{"type": "problem-example-hint", "attr": {
        "index": str(i + 1), "input-ref": f"https://eolympusercontent.com/files/pebbles{i + 1}.txt",
        "output-ref": f"https://eolympusercontent.com/objects/{i + 101:x}"}} for i in range(count)]
    return data


def html(data, *, pretty=False):
    # Split inside a key/escape/record, independent of script and JSON boundaries.
    flight = "".join(f"{i}:" + json.dumps(node, ensure_ascii=True, indent=2 if pretty else None) + "\n"
                     for i, node in enumerate(data))
    cuts = [0, 13, 87, len(flight)]
    chunks = [flight[a:b] for a, b in zip(cuts, cuts[1:])]
    return ('<!doctype html><h2 class="ecm-heading">Input</h2><pre>Loading</pre>\n'
            '<h2 class="ecm-heading">Output</h2><pre>Loading</pre>\n'
            '<script>self.__next_f.push([0])</script>\n'
            '<script>self.__next_f.push([2,"ignored"])</script>\n'
            + "".join('<script>self.__next_f.push(' + json.dumps([1, chunk]) + ')</script>\n'
                      for chunk in chunks))


def case(name, data=None, *, pairs=None, url=URL, native="73", failure=None, reason=None,
         title="Synthetic Pebbles", time_ms=1750, memory_bytes=402653184, warnings=None,
         raw=None, status=200, headers=None, wire=True, sample_status=None, pretty=False):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    data = nodes() if data is None else data
    pairs = [PAIR] if pairs is None else pairs
    assert len(pairs) == len(set(pairs)), "sample pairs must be distinct"
    canonical = "https://eolymp.com/problems/" + native
    if failure:
        expect = {"failure": failure}
        if reason is not None:
            expect["reason"] = reason
    else:
        limits = {key: value for key, value in [("time_ms", time_ms), ("memory_bytes", memory_bytes)] if value is not None}
        expect = {"identity": "eolymp:" + native, "url": canonical, "kind": "batch", "limits": limits,
                  "availability": {"title": title is not None, "kind": True,
                                   "time_ms": time_ms is not None, "memory_bytes": memory_bytes is not None},
                  "warnings": warnings or [], "samples": [{"input": a.decode(), "answer": b.decode()} for a, b in pairs]}
        if title is not None:
            expect["title"] = title
    text = 'adapter = "eolymp"\ninput = ' + toml(url) + '\nselection = "problem"\nexpect = ' + toml(expect) + '\n'

    def exchange(target, code, body, kind, extra_headers=None):
        nonlocal text
        index = text.count("[[exchange]]")
        file = f"body-{index}." + ("html" if kind == "text/html" else "bin")
        (directory / file).write_bytes(body)
        record = {"url": target, "conditional": False, "status": code,
                  "headers": extra_headers if extra_headers is not None else [["Content-Type", kind]],
                  "body": file, "body_encoding": "identity"}
        text += "\n[[exchange]]\n" + "".join(f"{key} = {toml(value)}\n" for key, value in record.items())

    if wire:
        exchange(canonical, status, (raw if raw is not None else html(data, pretty=pretty)).encode(), "text/html", headers)
        if not failure or sample_status is not None:
            for i, (child, pair) in enumerate(zip(data[2]["children"], pairs)):
                for side, field in enumerate(("input-ref", "output-ref")):
                    code = sample_status[2] if sample_status and (i, side) == sample_status[:2] else 200
                    exchange(child["attr"][field], code, pair[side], "application/octet-stream")
                    if code != 200:
                        break
                if code != 200:
                    break
    (directory / "case.toml").write_text(text, encoding="utf-8", newline="\n")


def main():
    case("ordinary")
    pairs = [(b"2 18\n", b"20\n"), (b"\r\n5 26\r\n", b"31\n\n"), (b"8 35", b"43\r")]
    case("three-examples", nodes(3), pairs=pairs)
    case("zero-examples", nodes(0), pairs=[], warnings=["no_samples"])
    case("twenty-examples", nodes(20), pairs=[(f"{i} 60\n".encode(), f"{i + 60}\n".encode()) for i in range(20)])
    case("over-twenty", nodes(21), failure="parser_failure", reason="pairing")
    for name, url in [("language-prefix", "https://eolymp.com/uk/problems/73/?a=b#ignored"),
                      ("www-host", "http://www.eolymp.com/problems/73"),
                      ("basecamp-host", "https://basecamp.eolymp.com/en/problems/73/")]:
        case(name, url=url)
    for number in (1, 9999999):
        data = nodes(); data[0]["number"] = number
        case(f"identity-{number}", data, native=str(number), url=f"https://eolymp.com/problems/{number}")
    case("unknown-404", status=404, raw='<html>NEXT_HTTP_ERROR_FALLBACK;404</html>', failure="not_found", reason="")
    data = nodes(); data[0]["type"] = "QUIZ"
    case("non-program", data, failure="unsupported", reason="kind")
    data = nodes(); data[0]["number"] = 74
    case("number-mismatch", data, failure="unrecognized", reason="markers")
    for index, name in enumerate(("problem", "constraints", "examples")):
        data = nodes(); data.append(copy.deepcopy(data[index]))
        case("duplicate-" + name, data, failure="unrecognized", reason="markers")
        data = nodes(); data.pop(index)
        case("missing-" + name, data, failure="unrecognized", reason="markers")
    for name, ref in [("host", "https://elsewhere.invalid/files/a.txt"), ("scheme", "http://eolympusercontent.com/files/a.txt"),
                      ("userinfo", "https://user@eolympusercontent.com/files/a.txt"), ("port", "https://eolympusercontent.com:443/files/a.txt"),
                      ("query", "https://eolympusercontent.com/files/a.txt?x=1"), ("fragment", "https://eolympusercontent.com/objects/ab#x"),
                      ("upper", "https://eolympusercontent.com/objects/AB"), ("empty", "https://eolympusercontent.com/files/.txt"),
                      ("dot", "https://eolympusercontent.com/files/../files/a.txt"), ("path", "https://eolympusercontent.com/images/a.txt")]:
        data = nodes(); data[2]["children"][0]["attr"]["input-ref"] = ref
        case("bad-ref-" + name, data, failure="parser_failure", reason="pairing")
    for name, index in [("index-gap", "2"), ("index-zero", "0"), ("index-leading-zero", "01"), ("index-number", 1)]:
        data = nodes(); data[2]["children"][0]["attr"]["index"] = index
        case(name, data, failure="parser_failure", reason="pairing")
    data = nodes(); data[2]["children"][0]["type"] = "wrong"
    case("bad-child", data, failure="parser_failure", reason="pairing")
    data = nodes(); del data[2]["children"][0]["attr"]["output-ref"]
    case("unpaired-ref", data, failure="parser_failure", reason="pairing")
    for name, side, code in [("sample-404", 0, 404), ("output-404", 1, 404), ("sample-201", 0, 201)]:
        case(name, failure="parser_failure", reason="pairing", sample_status=(0, side, code))
    for name, value, title in [("title-empty", " \t\n", None), ("title-long", "x" * 1025, None),
                               ("escaped-strings", '  Pebbles {"number":74} \\ "quoted" λ ', 'Pebbles {"number":74} \\ "quoted" λ')]:
        data = nodes(); data[0]["title"] = value
        case(name, data, title=title, warnings=["title_unparsed"] if title is None else [])
    for name, cpu, memory in [("limits-zero-invalid", "0", "n/a"), ("limits-missing", None, None),
                               ("limits-number", 1750, 402653184), ("limits-overflow", "9007199254740993", "9223372036854775808"),
                               ("limits-signed", "+1750", "-1"), ("limits-fractional", "1.5", "0")]:
        data = nodes(); data[1]["attr"] = {key: value for key, value in [("cpu-limit-max", cpu), ("memory-limit-max", memory)] if value is not None}
        case(name, data, time_ms=None, memory_bytes=None, warnings=["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"])
    data = nodes(); data[1]["attr"]["cpu-limit-max"] = "0"
    case("cpu-zero", data, time_ms=None, warnings=["limits_unparsed{time_ms}"])
    data = nodes(); data[1]["attr"]["memory-limit-max"] = "invalid"
    case("memory-invalid", data, memory_bytes=None, warnings=["limits_unparsed{memory_bytes}"])
    data = nodes(); data[0]["statement"] = {"type": "paragraph", "children": ["This is an interactive problem. Print any valid answer with absolute error."]}
    case("prose-ignored", data, raw=html(data) + "<p>This is an interactive problem. Print any valid answer with absolute error.</p>")
    case("pretty-json", pretty=True)
    raw_pairs = [(b"\r\n A\t\xc2\xa0&\rB\r\n", b""), (b"\x00raw\xff".replace(b"\xff", "λ".encode()), b"tail  ")]
    case("raw-bytes", nodes(2), pairs=raw_pairs)
    case("challenge", raw='<title>Just a moment...</title><div id="cf-challenge-running"></div>', failure="challenge", reason="")
    case("challenge-header", raw='', headers=[["cf-mitigated", "challenge"]], failure="challenge", reason="")
    case("challenge-403", raw='<title>Just a moment...</title>', status=403, failure="challenge", reason="")
    case("login", raw='', status=302, headers=[["Location", "https://eolymp.com/signin"]], failure="auth_required", reason="")
    case("malformed-chunk", raw='<script>self.__next_f.push([1,broken])</script>', failure="parser_failure", reason="metadata")
    case("chunk-not-string", raw='<script>self.__next_f.push([1,{}])</script>', failure="parser_failure", reason="metadata")
    case("loading-only", raw='<h2 class="ecm-heading">Input</h2><pre>Loading</pre>', failure="unrecognized", reason="markers")
    paths = ["/compete/42/problem/73", "/signin", "/problems", "/problems/", "/users", "/users/73", "/", "/en/problems",
             "/problems/073", "/problems/0", "/problems/10000000", "/problems/-1", "/problems/73/submit", "/ENG/problems/73",
             "/EN/problems/73", "/e/problems/73", "/problems/%37%33", "/problems/73//"]
    for i, path in enumerate(paths):
        case(f"unsupported-{i:02}", url="https://eolymp.com" + path, wire=False, failure="unsupported", reason="url")
    for name, url in [("host", "https://other.eolymp.com/problems/73"), ("userinfo", "https://user@eolymp.com/problems/73"),
                      ("port", "https://eolymp.com:444/problems/73")]:
        case("unsupported-" + name, url=url, wire=False, failure="unsupported")


if __name__ == "__main__":
    main()
