"""Rebuild synthetic Szkopuł OIOIOI pages; standard library only, no network."""
import html
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "sites" / "szkopul"
KEY = "Yb04CMWb5dkJbro4Hhmexx_E"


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


def url(key=KEY):
    return f"https://szkopul.edu.pl/problemset/problem/{key}/site/?key=statement"


def page(content, title="Zadanie Syntetyczni narciarze (nar)", language="pl"):
    return (f'<!doctype html><html lang="{language}"><div class="problem-title"><h1>{html.escape(title)}</h1></div>'
            f'<div class="nav-content">{content}</div></html>')


def pdf(key=KEY, **kwargs):
    return page(f'<object type="application/pdf" data="/problemset/problem/{key}/statement/"></object>', **kwargs)


def inline(content, memory="Limit pamięci: 64 MB", **kwargs):
    return page(f'<div width="100%" height="800px"><h1>Statement title</h1>'
                f'<h3>{memory}</h3><h2>Przykład</h2>{content}</div>', **kwargs)


def example(a, b, input_label="Dla danych wejściowych:", answer_label="poprawną odpowiedzią jest:", tag="b"):
    return (f'<p><{tag}>{input_label}</{tag}></p>\n<pre>\n{html.escape(a)}</pre>'
            f'<p>{answer_label}</p>\n<pre>\n{html.escape(b)}</pre>')


def case(name, bodies, *, pairs=None, warnings=None, title="Syntetyczni narciarze", memory=64 << 20,
         key=KEY, input_url=None, failure=None, reason=None, statuses=None, headers=None, languages=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    canonical = url(key)
    if failure:
        expect = {"failure": failure}
        if reason is not None:
            expect["reason"] = reason
    else:
        pairs = pairs or []
        assert len(pairs) == len(set(pairs)), "sample pairs must be distinct"
        expect = {"identity": "szkopul:" + key, "url": canonical, "kind": "batch",
                  "limits": {} if memory is None else {"memory_bytes": memory},
                  "availability": {"title": title is not None, "kind": True, "time_ms": False,
                                   "memory_bytes": memory is not None},
                  "warnings": warnings or [], "samples": [{"input": a, "answer": b} for a, b in pairs]}
        if title is not None:
            expect["title"] = title
    record = f'adapter = "szkopul"\ninput = {toml(input_url or canonical)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    for i, body in enumerate(bodies):
        filename = f"body-{i}.html"
        (directory / filename).write_bytes(body.encode("utf-8"))
        exchange = {"url": canonical, "request_language": (languages or ["pl", "en"])[i],
                    "conditional": False, "status": (statuses or [200] * len(bodies))[i],
                    "headers": (headers or [[["Content-Type", "text/html; charset=utf-8"],
                                               ["Vary", "Accept-Language"]]] * len(bodies))[i],
                    "body": filename, "body_encoding": "identity"}
        record += "\n[[exchange]]\n" + "".join(f"{k} = {toml(v)}\n" for k, v in exchange.items())
    (directory / "case.toml").write_text(record, encoding="utf-8", newline="\n")


def main():
    pairs = [("7 13 \n", "20\n")]
    ordinary = inline(example(*pairs[0]))
    case("ordinary", [ordinary], pairs=pairs)
    case("pdf-both", [pdf(), pdf(title="Task Synthetic Skiers (nar)", language="en")],
         pairs=[], memory=None, warnings=["statement_pdf", "no_samples"])
    english = [("9 18\n", "27\n")]
    case("english-fallback", [pdf(), inline(example(*english[0], input_label="For the input data:",
         answer_label="the correct result is:"), title="Task Synthetic Skiers (nar)", language="en",
         memory="Memory limit: 128 MB")], title="Synthetic Skiers", memory=128 << 20,
         pairs=english, warnings=["statement_language{en}"])
    mixed = [("11 22 \n", "33 \n")]
    case("english-ui-polish-statement", [pdf(), inline(example(*mixed[0]), title="Task Rectangles (pro)", language="en")],
         title="Rectangles", pairs=mixed, warnings=["statement_language{en}"])
    labels = [
        ("Dla danych wejściowych:", "poprawną odpowiedzią jest:"),
        ("natomiast dla danych:", "poprawnym wynikiem jest:"),
        ("A DLA DANYCH", "PRAWIDŁOWĄ ODPOWIEDZIĄ JEST"),
        ("zaś dla danych wejściowych :", "prawidłowym wynikiem jest :"),
        ("For the input data:", "the correct result is:"),
        ("and for the input:", "The correct answer is:"),
        ("For the input", "the correct output is"),
    ]
    several = [(f"{i + 20} 5\n", f"{i + 25}\n") for i in range(len(labels))]
    content = "".join(example(a, b, x, y, tag="strong" if i % 2 else "b")
                      for i, ((a, b), (x, y)) in enumerate(zip(several, labels)))
    case("label-variants", [inline(content)], pairs=several)
    for count in [64, 65]:
        bounded = [(f"{i + 100} 1\n", f"{i + 101}\n") for i in range(count)]
        body = inline("".join(example(a, b) for a, b in bounded))
        case(f"samples-{count}", [body], pairs=bounded,
             **({"failure": "parser_failure", "reason": "too_many_samples"} if count == 65 else {}))
    plain = '<p>Dla danych:</p><pre>31 4</pre><p>poprawną odpowiedzią jest:</p><pre>35</pre>'
    case("plain-paragraph-labels", [inline(plain)], pairs=[("31 4\n", "35\n")])
    nested = '<p>Example: <strong>Dla danych:</strong></p><pre>32 4</pre><p>Answer: <b>poprawną odpowiedzią jest:</b></p><pre>36</pre>'
    case("nested-labels", [inline(nested)], pairs=[("32 4\n", "36\n")])
    raw = '<p><b>Dla danych:</b><pre>\r\nA\rB\r\nC&nbsp;&amp;<br>D  </pre><p><strong>poprawną odpowiedzią jest:</strong><pre>\nżółć&#13;&#10;fin</pre>'
    case("canonical-bytes", [inline(raw)], pairs=[("A\nB\nC &\nD  \n", "żółć\nfin\n")])
    empty = '<p>Dla danych:</p><pre></pre><p>poprawną odpowiedzią jest:</p><pre></pre>'
    case("empty-sides", [inline(empty)], pairs=[("", "")])
    case("no-samples", [inline("<p>Other prose</p>")], warnings=["no_samples"])
    case("no-limits", [inline(plain, memory="Other heading")], pairs=[("31 4\n", "35\n")], memory=None)
    case("invalid-memory", [inline(plain, memory="Limit pamięci: 0 MB")], pairs=[("31 4\n", "35\n")],
         memory=None, warnings=["limits_unparsed{memory_bytes}"])
    for name, title, expected in [("title-no-suffix", "Zadanie Syntetyczni narciarze", "Syntetyczni narciarze"),
                                  ("title-unprefixed", "18-latki (18l)", "18-latki"),
                                  ("title-long-suffix", "Task Name (abcdefghijk)", "Name (abcdefghijk)"),
                                  ("title-uppercase-suffix", "Task Name (Ab)", "Name (Ab)"),
                                  ("title-empty", "", None)]:
        case(name, [inline(plain, title=title)], pairs=[("31 4\n", "35\n")], title=expected,
             warnings=["title_unparsed"] if expected is None else [])
    malformed = {
        "missing-input-pre": '<p>Dla danych:</p><div>missing pre</div><p>poprawną odpowiedzią jest:</p><pre>1</pre>',
        "missing-answer-pre": '<p>Dla danych:</p><pre>2</pre><p>poprawną odpowiedzią jest:</p>',
        "answer-first": '<p>poprawną odpowiedzią jest:</p><pre>3</pre>',
        "two-inputs": '<p>Dla danych:</p><pre>4</pre><p>For the input:</p><pre>5</pre>',
        "dangling-input": '<p>Dla danych:</p><pre>6</pre>',
        "valid-then-broken": example("37", "38") + '<p>Dla danych:</p>',
    }
    for name, content in malformed.items():
        case(name, [inline(content)], warnings=["samples_unparsed", "no_samples"])
    for name, body in [
        ("missing-title", ordinary.replace('class="problem-title"', 'class="other"')),
        ("missing-h1", ordinary.replace('<h1>Zadanie', '<h4>Zadanie').replace('(nar)</h1>', '(nar)</h4>')),
        ("two-h1", ordinary.replace('</h1></div>', '</h1><h1>Extra</h1></div>')),
        ("missing-content", ordinary.replace('class="nav-content"', 'class="other"')),
        ("missing-statement", page("<p>Unknown statement</p>")),
        ("wrong-pdf-path", pdf().replace('/statement/"', '/other/"')),
        ("wrong-inline-height", ordinary.replace('height="800px"', 'height="700px"')),
    ]:
        case(name, [body], failure="unrecognized", reason="markers")
    case("http-404", ["Unknown key"], failure="not_found", reason="", statuses=[404])
    case("login-redirect", [""], failure="auth_required", reason="", statuses=[302], headers=[[["Location", "/login"]]])
    case("login-body", ['<form id="login-form"></form>'], failure="auth_required", reason="")
    case("challenge", ["<title>Just a moment</title>"], failure="challenge", reason="")
    case("challenge-header", [""], failure="challenge", reason="", headers=[[["cf-mitigated", "challenge"]]])
    case("bare-url", [ordinary], pairs=pairs, input_url=url().split('?')[0])
    for name, key in [("short-key", "18l"), ("opaque-key", "kzUlU--NjB0KKAGvz2es62f8"),
                      ("one-char-key", "_"), ("max-key", "A" * 32)]:
        case(name, [inline(plain)], key=key, pairs=[("31 4\n", "35\n")])
    unsupported = ["/", "/problemset/", "/c/oi/", f"/problemset/problem/{KEY}/statement/",
                   f"/problemset/problem/{KEY}/site/?key=submissions", f"/problemset/problem/{KEY}/site/?key=submit",
                   f"/problemset/problem/{KEY}/site/?key=statement&x=1", f"/problemset/problem/{KEY}/site",
                   "/problemset/problem//site/", "/problemset/problem/" + "a" * 33 + "/site/",
                   "/problemset/problem/a.b/site/", "/problemset/problem/%C3%A9/site/"]
    for i, path in enumerate(unsupported):
        case(f"unsupported-{i:02}", [], input_url="https://szkopul.edu.pl" + path, failure="unsupported")
    for i, host in enumerate(["www.szkopul.edu.pl", "szkopul.edu.pl:444", "user@szkopul.edu.pl"]):
        case(f"unsupported-host-{i}", [], input_url=f"https://{host}/problemset/problem/18l/site/", failure="unsupported")


if __name__ == "__main__":
    main()
