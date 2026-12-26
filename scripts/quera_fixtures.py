"""Rebuild invented Quera Next.js/Markdown fixtures; standard library only."""
import copy
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1] / "tests/fixtures/sites/quera"
URL = "https://quera.org/problemset/368743"
LIMITS = "+ محدودیت زمان: 1 ثانیه\n+ محدودیت حافظه: 256 مگابایت\n----------\n"
PAIRS = [("20 31\n", "51\n"), ("3 8\n", "11\n")]


def markdown(pairs=PAIRS, *, numbered=True, fence="```", info="text"):
    return "\n".join(
        f"## ورودی نمونه{' ' + str(i) if numbered else ''}\n\n{fence}{info}\n{a}{fence}\n"
        f"## خروجی نمونه{' ' + str(i) if numbered else ''}\n{fence}\n{b}{fence}\n"
        for i, (a, b) in enumerate(pairs, 1))


BASE = {"pk": 368743, "name": " Synthetic   Balance ", "allowed_file_types": ["Text", "Zip"],
        "has_sample_test": False, "description": (LIMITS + markdown()).replace("\n", "\r\n")}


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


def changed(**fields):
    data = copy.deepcopy(BASE)
    data.update(fields)
    return data


def html(data):
    return ('<!doctype html><meta charset="utf-8"><script id="__NEXT_DATA__" type="application/json">'
            + json.dumps({"props": {"pageProps": {"problem": data}}}, ensure_ascii=False)
            + '</script>\n')


def case(name, data=None, *, failure=None, reason=None, warnings=(), title="Synthetic Balance",
         time_ms=1000, memory_bytes=256 * 2**20, pairs=PAIRS, status=200, headers=None,
         raw=None, url=URL, wire=True, pk="368743", encoding="identity"):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = f"https://quera.org/problemset/{pk}"
    if failure:
        expect = {"failure": failure}
        if reason is not None:
            expect["reason"] = reason
    else:
        assert len(pairs) == len(set(pairs)), "sample pairs must be distinct"
        expect = {"identity": f"quera:{pk}", "url": canonical, "kind": "batch",
                  "limits": {key: value for key, value in [("time_ms", time_ms), ("memory_bytes", memory_bytes)] if value is not None},
                  "availability": {"title": title is not None, "kind": True,
                                   "time_ms": time_ms is not None, "memory_bytes": memory_bytes is not None},
                  "warnings": list(warnings), "samples": [{"input": a, "answer": b} for a, b in pairs]}
        if title is not None:
            expect["title"] = title
    text = f'adapter = "quera"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        body = raw if raw is not None else html(data if data is not None else BASE)
        (directory / "body-0.html").write_text(body, encoding="utf-8", newline="")
        exchange = {"url": canonical, "conditional": False, "status": status,
                    "headers": headers or [["Content-Type", "text/html; charset=utf-8"]],
                    "body": "body-0.html", "body_encoding": encoding}
        text += "\n[[exchange]]\n" + "".join(f"{key} = {toml(value)}\n" for key, value in exchange.items())
    (directory / "case.toml").write_text(text, encoding="utf-8", newline="\n")


def main():
    case("ordinary")
    case("single-unnumbered", changed(description=LIMITS + markdown(PAIRS[:1], numbered=False)), pairs=PAIRS[:1])
    case("persian-digits", changed(description=LIMITS.replace("1 ثانیه", "۰٫۵ ثانیه").replace("256", "۲۵۶") + markdown().replace("نمونه 1", "نمونه ۱").replace("نمونه 2", "نمونه ۲")), time_ms=500)
    case("arabic-indic-digits", changed(description=LIMITS.replace("1 ثانیه", "٠٫٥ ثانیه").replace("256", "٢٥٦") + markdown()), time_ms=500)
    case("ascii-digits", changed(description=LIMITS.replace("1 ثانیه", "0.5 ثانیه") + markdown()), time_ms=500)
    for marker in ["-", "*"]:
        case("list-" + ("dash" if marker == "-" else "star"), changed(description=LIMITS.replace("+", marker) + markdown()))
    case("missing-limits", changed(description="----------\n" + markdown()), time_ms=None, memory_bytes=None,
         warnings=["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"])
    for label, unit, field in [("زمان", "ثانیه", "time_ms"), ("حافظه", "مگابایت", "memory_bytes")]:
        for name, value in [("malformed", "oops"), ("zero", "0"), ("negative", "-1"), ("exponent", "1e3"),
                            ("overflow", str(2**64)), ("fractional-unit", "0.0000001"), ("trailing-point", "1.")]:
            lines = LIMITS.splitlines(keepends=True)
            index = 0 if field == "time_ms" else 1
            lines[index] = f"+ محدودیت {label}: {value} {unit}\n"
            case(f"limit-{field}-{name}", changed(description="".join(lines) + markdown()),
                 **{field: None}, warnings=[f"limits_unparsed{{{field}}}"])
        duplicate = f"+ محدودیت {label}: 1 {unit}\n"
        case(f"duplicate-{field}", changed(description=duplicate + LIMITS + markdown()), **{field: None}, warnings=[f"limits_unparsed{{{field}}}"])
    case("limits-after-rule-ignored", changed(description=LIMITS + "+ محدودیت زمان: 9 ثانیه\n" + markdown()))
    case("zip-only", changed(allowed_file_types=["Zip"], description="## خروجی نمونه\nprose"), failure="unsupported", reason="kind")
    case("pk-mismatch", changed(pk=368740), failure="unrecognized", reason="markers")
    case("pk-missing", changed(pk=None), failure="unrecognized", reason="markers")
    case("missing-next-data", raw="<h1>Invented app page</h1>", failure="unrecognized", reason="markers")
    case("two-next-data", raw=html(BASE) + html(BASE), failure="unrecognized", reason="markers")
    case("missing-problem", raw='<script id="__NEXT_DATA__">{"props":{"pageProps":{}}}</script>', failure="unrecognized", reason="markers")
    case("malformed-json", raw='<script id="__NEXT_DATA__">{</script>', failure="parser_failure", reason="metadata")
    for name, text in [
        ("heading-prose", "## ورودی نمونه\nInvented prose\n```\n1\n```\n"),
        ("output-first", "## خروجی نمونه\n```\n1\n```\n"),
        ("two-inputs", "## ورودی نمونه\n```\n1\n```\n## ورودی نمونه\n```\n2\n```\n"),
        ("dangling-input", "## ورودی نمونه\n```\n1\n```\n"),
        ("unclosed-fence", "## ورودی نمونه\n```\n1\n"),
        ("missing-fence", "## ورودی نمونه\n"),
    ]:
        case(name, changed(description=LIMITS + text), failure="parser_failure", reason="pairing")
    case("tilde-fence", changed(description=LIMITS + markdown(fence="~~~~", info="invented language")))
    case("number-is-not-identity", changed(description=LIMITS + markdown().replace("خروجی نمونه 1", "خروجی نمونه 9")))
    exact = [("\n leading  \n\t<&amp;>\n\n", "پاسخ  \n"), ("## ورودی نمونه\n", "~~~\n")]
    case("canonical-bytes", changed(description=(LIMITS + markdown(exact)).replace("\n", "\r")), pairs=exact)
    case("no-samples", changed(description=LIMITS + "Invented prose."), pairs=[], warnings=["no_samples"])
    case("sample-test-flag-ignored", changed(has_sample_test=True, description=LIMITS), pairs=[], warnings=["no_samples"])
    empty = [("", "")]
    case("empty-sample", changed(description=LIMITS + markdown(empty, numbered=False)), pairs=empty)
    case("file-types-absent", {key: value for key, value in BASE.items() if key != "allowed_file_types"})
    case("headings-inside-code", changed(description=LIMITS + "```md\n## ورودی نمونه\n```\n"), pairs=[], warnings=["no_samples"])
    for count in [64, 65]:
        pairs = [(f"{i}\n", f"{i + 1}\n") for i in range(count)]
        case(f"samples-{count}", changed(description=LIMITS + markdown(pairs)), pairs=pairs,
             **({"failure": "parser_failure", "reason": "too_many_samples"} if count > 64 else {}))
    case("english-hints", changed(description=LIMITS + "Absolute error allowed. Print any valid answer.\n" + markdown()), warnings=["tolerance_hint", "multiple_answers_hint"])
    for name, title in [("empty", " \t "), ("long", "x" * 1025), ("missing", None)]:
        case("title-" + name, changed(name=title), title=None, warnings=["title_unparsed"])
    case("http-404-app-router", status=404, raw='<html><script>self.__next_f.push([1,"Invented not found"])</script></html>', failure="not_found", reason="")
    case("login-redirect", status=302, raw="", headers=[["Location", "/accounts/login/?next=/problemset/368743"]], failure="auth_required", reason="")
    case("challenge", raw="<title>Just a moment</title>", failure="challenge", reason="")
    case("challenge-header", headers=[["cf-mitigated", "challenge"]], failure="challenge", reason="")
    case("http-403", status=403, failure="challenge", reason="")
    case("host-normalization", url="http://www.quera.org/problemset/368743/?ignored=1#submit")
    case("contest-path", url="https://quera.org/contest/42/problemset/1", wire=False, failure="unsupported", reason="contest_no_parser")
    for index, path in enumerate(["/dashboard/", "/billing/", "/accounts/", "/employer/", "/course/", "/r/", "/college/campaign/", "/", "/problemset/0", "/problemset/01", "/problemset/1000000000", "/problemset/۱", "/problemset/1/edit", "/problemset"]):
        case(f"unsupported-path-{index:02}", url="https://quera.org" + path, wire=False, failure="unsupported", reason="url")
    for index, url in enumerate(["https://other.quera.org/problemset/1", "https://quera.org:444/problemset/1", "https://user@quera.org/problemset/1"]):
        case(f"unsupported-authority-{index}", url=url, wire=False, failure="unsupported")
    for pk in ["1", "999999999"]:
        case("identity-" + pk, changed(pk=int(pk)), url=f"https://quera.org/problemset/{pk}", pk=pk)


if __name__ == "__main__":
    main()
