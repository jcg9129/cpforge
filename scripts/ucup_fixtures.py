#!/usr/bin/env python3
"""Rebuild synthetic Universal Cup replays using the shared QOJ ZIP writer."""
import json
from pathlib import Path

from qoj_fixtures import archive, exchange

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "sites" / "ucup"
HOST = "https://contest.ucup.ac"
CONTEST = HOST + "/contest/4937"
URL = CONTEST + "/problem/28900"
DOWNLOAD = HOST + "/download.php?type=problem&id=28900&contest_id=4937"
CACHED = HOST + "/cached-downloads/" + "a" * 64 + "/" + "b" * 64
TITLE = "Synthetic Universal Cup. Stage 10: Nowy Sącz"
PAGE = '''<!doctype html><title>Acrobats - Problem - Universal Cup Judging System</title>
<h1 class="d-none d-sm-block">Universal Cup</h1><h1 class="d-block d-sm-none">UCup</h1>
<div class="uoj-content">
<div class="page-header row">
<h1 class="col-md-3 text-left"><small> The 9th Example Cup. Stage 3: Grand Prix of Somewhere </small></h1>
<h1 class="col-md-7 text-center"> B. Acrobats </h1>
<div class="col-md-2 text-right" id="contest-countdown"></div>
</div>
<span class="badge">Time Limit: 4 s</span>
<span class="badge">Memory Limit: 1024 MB</span>
<div id="tab-statement"><iframe id="statements-pdf" src="/contest/4937/problem/28900/statement/en.pdf"></iframe></div>
<div id="tab-submit-answer"><form><div class="form-group" id="form-group-answer_answer"></div></form></div>
<a href="/download.php?type=problem&amp;id=28900&amp;contest_id=4937">Attachments</a></div>'''
PAIRS = [("1 2\r\n", "3"), ("4 5\r", "9\n")]
ZIP = archive([(f"ex_{i}.{ext}", value.encode(), {"method": 8 if (i == 1) == (ext == "ans") else 0})
               for i, pair in enumerate(PAIRS, 1) for ext, value in zip(("in", "ans"), pair)])
MEMBERS = [(chr(65 + i), 28900 + i) for i in range(14)]
PROBLEM_HEADERS = '<thead><tr><th>#</th><th>Problem</th></tr></thead>'


def other_table(headers):
    return ('<div class="table-responsive"><table class="table table-bordered"><thead><tr>'
            + ''.join(f'<th>{header}</th>' for header in headers)
            + '</tr></thead><tbody><tr><td colspan="233">None</td></tr></tbody></table></div>')


def dashboard(members=MEMBERS):
    rows = "".join(f'<tr><td>{label}</td><td><a href="/contest/4937/problem/{number}">Task {number}</a></td></tr>'
                   for label, number in members)
    return (f"<!doctype html><title>{TITLE} - Dashboard - Contest - Universal Cup Judging System</title>"
            '<div class="table-responsive"><table class="table table-bordered table-hover table-striped table-text-center">'
            f'{PROBLEM_HEADERS}<tbody>{rows}</tbody></table></div>'
            + other_table(['Title', 'Content', 'Time'])
            + other_table(['Asker', 'When', 'Questions']))


def toml(value):
    if isinstance(value, dict):
        return "{" + ", ".join(f"{key} = {toml(item)}" for key, item in value.items()) + "}"
    if isinstance(value, (tuple, list)):
        return "[" + ", ".join(map(toml, value)) + "]"
    return json.dumps(value, ensure_ascii=False)


def problem_expect(pairs=PAIRS, warnings=(), title="Acrobats", time=4000, memory=1073741824):
    return dict(identity="ucup:28900", url=URL, **({"title": title} if title is not None else {}), kind="batch",
                limits={key: value for key, value in (("time_ms", time), ("memory_bytes", memory))
                        if value is not None},
                availability=dict(title=title is not None, kind=True, time_ms=time is not None, memory_bytes=memory is not None),
                warnings=list(warnings), samples=[dict(input=a, answer=b) for a, b in pairs])


def contest_expect(members=MEMBERS):
    return dict(identity="ucup:4937", url=CONTEST, title=TITLE,
                availability=dict(title=True, kind=False, time_ms=False, memory_bytes=False),
                warnings=[], members=[(label, f"ucup:{number}") for label, number in members])


def case(name, exchanges, expect, selection="problem", input_url=None):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    record = dict(adapter="ucup", input=input_url or (CONTEST if selection == "contest" else URL),
                  selection=selection, expect=expect)
    text = "".join(f"{key} = {toml(value)}\n" for key, value in record.items())
    for index, (url, body, status, headers) in enumerate(exchanges):
        filename = f"body-{index}.bin"
        (directory / filename).write_bytes(body.encode() if isinstance(body, str) else body)
        record = dict(url=url, conditional=False, status=status, headers=headers,
                      body=filename, body_encoding="identity")
        text += "\n[[exchange]]\n" + "".join(f"{key} = {toml(value)}\n" for key, value in record.items())
    (directory / "case.toml").write_text(text, encoding="utf-8", newline="\n")


def main():
    page = exchange(URL, PAGE)
    direct = [page, exchange(DOWNLOAD, ZIP)]
    case("ordinary", direct, problem_expect())
    case("redirect", [page, exchange(DOWNLOAD, b"", 302, [("Location", CACHED)]), exchange(CACHED, ZIP)], problem_expect())
    case("no-attachment", [exchange(URL, PAGE.replace("type=problem", "type=other"))],
         problem_expect([], ["no_samples"]))
    case("wrong-contest-attachment", [exchange(URL, PAGE.replace("contest_id=4937", "contest_id=4938"))],
         problem_expect([], ["no_samples"]))
    case("no-pairs", [page, exchange(DOWNLOAD, archive([("statement.pdf", b"ignored")]))],
         problem_expect([], ["no_samples"]))
    for name, changed, expected in [
        ("title-from-header", PAGE.replace("Acrobats - Problem", "Other - Problem"), problem_expect()),
        ("matching-title-prefix", PAGE.replace(" B. Acrobats ", " Z999. Acrobats "), problem_expect()),
        ("decimal-time", PAGE.replace("4 s", "0.125 s"), problem_expect(time=125)),
        ("fractional-ms", PAGE.replace("4 s", "0.0001 s"), problem_expect(time=None, warnings=["limits_unparsed{time_ms}"])),
        ("invalid-memory", PAGE.replace("1024 MB", "unknown MB"), problem_expect(memory=None, warnings=["limits_unparsed{memory_bytes}"])),
    ]:
        case(name, [exchange(URL, changed), direct[1]], expected)
    for name, title, expected in [
        ("unprefixed-title", "Acrobats", "Acrobats"),
        ("collapsed-title", " B.  <em>Acrobats</em> ", "Acrobats"),
        ("numeric-title-prefix", "#28900. Acrobats", "#28900. Acrobats"),
        ("invalid-title-prefix", "b. Acrobats", "b. Acrobats"),
        ("multi-letter-title-prefix", "AB. Acrobats", "AB. Acrobats"),
        ("long-title-prefix", "A1234. Acrobats", "A1234. Acrobats"),
        ("missing-space-title", "B.Acrobats", "B.Acrobats"),
        ("empty-title-prefix", ". Acrobats", ". Acrobats"),
        ("empty-prefix-name", " B. ", "B."),
        ("empty-title", " ", None),
        ("long-title", "x" * 1025, None),
    ]:
        warnings = ["title_unparsed"] if expected is None else []
        case(name, [exchange(URL, PAGE.replace(" B. Acrobats ", title)), direct[1]],
             problem_expect(title=expected, warnings=warnings))
    for marker in ["page-header", "uoj-content", "tab-statement"]:
        case("missing-" + marker, [exchange(URL, PAGE.replace(marker, "other"))], dict(failure="unrecognized", reason="markers"))
    for name, changed in [
        ("missing-centered-title", PAGE.replace("text-center", "text-left")),
        ("centered-title-outside-header", PAGE.replace("text-center", "text-left")
         + '<h1 class="text-center">Acrobats</h1>'),
        ("duplicate-centered-title", PAGE.replace('<div class="col-md-2', '<h1 class="text-center">Other</h1><div class="col-md-2')),
        ("duplicate-page-header", PAGE + '<div class="page-header"></div>'),
        ("old-page-header", PAGE.replace('<div class="page-header row">', '<div>')
         + '<h1 class="page-header">Acrobats</h1>'),
    ]:
        case(name, [exchange(URL, changed)], dict(failure="unrecognized", reason="markers"))
    for name, changed in [("no-answer", PAGE.replace("form-group-answer_answer", "other")),
                          ("multi-file", PAGE.replace("</form>", '<div class="form-group" id="form-group-answer_config"></div></form>'))]:
        case(name, [exchange(URL, changed)], dict(failure="unsupported", reason="kind"))
    for name, entries, failure, reason in [
        ("missing-partner", [("ex_1.in", b"1")], "parser_failure", "pairing"),
        ("both-partners", [("ex_1.in", b"1"), ("ex_1.ans", b"2"), ("ex_1.out", b"3")], "parser_failure", "pairing"),
        ("crc-mismatch", [("ex_1.in", b"1", {"crc": 0}), ("ex_1.ans", b"2")], "parser_failure", "attachment"),
        ("oversize-entry", [("ex_1.in", b"", {"size": 8388609}), ("ex_1.ans", b"2")], "unsupported", "sample_too_large"),
    ]:
        case(name, [page, exchange(DOWNLOAD, archive(entries))], dict(failure=failure, reason=reason))
    case("not-zip", [page, exchange(DOWNLOAD, b"not an archive")], dict(failure="parser_failure", reason="attachment"))
    case("oversize-body", [page, exchange(DOWNLOAD, b"", headers=[("Content-Length", "33554433")])],
         dict(failure="unsupported", reason="attachment_too_large"))
    for name, target, status in [("redirect-foreign", CACHED.replace("contest.ucup.ac", "qoj.ac"), 302),
                                 ("redirect-status", CACHED, 301), ("redirect-query", CACHED + "?x=1", 302)]:
        case(name, [page, exchange(DOWNLOAD, b"", status, [("Location", target)])], dict(failure="unrecognized", reason="redirect"))
    case("second-redirect", [page, exchange(DOWNLOAD, b"", 302, [("Location", CACHED)]),
                             exchange(CACHED, b"", 302, [("Location", CACHED)])], dict(failure="unrecognized", reason="redirect"))
    case("contest", [exchange(CONTEST, dashboard())], contest_expect(), "contest")
    case("contest-empty", [exchange(CONTEST, dashboard([]))], contest_expect([]), "contest")
    many = [(f"A{i}", i) for i in range(1, 52)]
    case("contest-51", [exchange(CONTEST, dashboard(many))], contest_expect(many), "contest")
    for name, members, reason in [
        ("label-lower", [("a", 28900)], "label"), ("label-long", [("ABCDE", 28900)], "label"),
        ("label-digit", [("1", 28900)], "label"), ("label-empty", [("", 28900)], "label"),
        ("duplicate-label", [("A", 28900), ("A", 28901)], "duplicate"),
        ("duplicate-member", [("A", 28900), ("B", 28900)], "duplicate"),
    ]:
        case("contest-" + name, [exchange(CONTEST, dashboard(members))], dict(failure="parser_failure", reason=reason), "contest")
    for name, href in [("foreign-link", "https://qoj.ac/problem/28900"),
                       ("other-contest", "/contest/4938/problem/28900"),
                       ("link-query", "/contest/4937/problem/28900?x=1"),
                       ("zero-problem", "/contest/4937/problem/0")]:
        body = dashboard([("A", 28900)]).replace("/contest/4937/problem/28900", href)
        case("contest-" + name, [exchange(CONTEST, body)], dict(failure="parser_failure", reason="member"), "contest")
    for name, body in [("missing-table", "<title>Dashboard</title>"),
                       ("duplicate-table", dashboard() + f"<table>{PROBLEM_HEADERS}</table>"),
                       ("wrong-headers", dashboard().replace(PROBLEM_HEADERS, '<thead><tr><th>#</th><th>Task</th></tr></thead>')),
                       ("reversed-headers", dashboard().replace(PROBLEM_HEADERS, '<thead><tr><th>Problem</th><th>#</th></tr></thead>')),
                       ("extra-header", dashboard().replace(PROBLEM_HEADERS, '<thead><tr><th>#</th><th>Problem</th><th>Other</th></tr></thead>')),
                       ("missing-thead", dashboard().replace(PROBLEM_HEADERS, '<tbody><tr><th>#</th><th>Problem</th></tr></tbody>'))]:
        case("contest-" + name, [exchange(CONTEST, body)], dict(failure="unrecognized", reason="markers"), "contest")
    for name, body in [
        ("other-tables", other_table(['Title']) + dashboard() + '<table></table>'),
        ("collapsed-headers", dashboard().replace(PROBLEM_HEADERS, '<thead><tr><th> # </th><th> <span>Problem</span> </th></tr></thead>')),
    ]:
        case("contest-" + name, [exchange(CONTEST, body)], contest_expect(), "contest")
    for name, replacement in [("missing-link", "Task 28900"),
                              ("multiple-links", '<a href="/contest/4937/problem/28900">One</a><a href="/contest/4937/problem/28901">Two</a>')]:
        body = dashboard([("A", 28900)]).replace('<a href="/contest/4937/problem/28900">Task 28900</a>', replacement)
        case("contest-" + name, [exchange(CONTEST, body)], dict(failure="parser_failure", reason="member"), "contest")
    for name, changed in [("missing-title", dashboard().replace(f"<title>{TITLE} - Dashboard - Contest - Universal Cup Judging System</title>", "")),
                          ("malformed-title", dashboard().replace(" - Dashboard", " - Other")),
                          ("empty-title", dashboard().replace(TITLE, ""))]:
        expected = contest_expect()
        del expected["title"]
        expected["availability"]["title"] = False
        expected["warnings"] = ["title_unparsed"]
        case("contest-" + name, [exchange(CONTEST, changed)], expected, "contest")
    labels = [("A", 1), ("Z999", 9999999)]
    case("contest-label-bounds", [exchange(CONTEST, dashboard(labels))], contest_expect(labels), "contest")
    case("contest-not-started", [exchange(CONTEST, "<div class='alert'>The contest has not started yet.</div>")],
         dict(failure="not_available", reason=""), "contest")
    for selection, url in [("problem", URL), ("contest", CONTEST)]:
        case(selection + "-login", [exchange(url, b"", 302, [("Location", "//contest.ucup.ac/login")])],
             dict(failure="auth_required", reason=""), selection)
        case(selection + "-404", [exchange(url, b"missing", 404)], dict(failure="not_found", reason=""), selection)
    paths = ["/", "/problem/28900", "/contest", "/contests", "/contest/0", "/contest/01", "/contest/12345678",
             "/contest/4937/problem/0", "/contest/4937/problem/01", "/contest/4937/problem/12345678",
             "/contest/4937/standings", "/contest/4937/problem/28900/statistics", "/games/1", "/submission/1", "/hack/1", "/login", "/download.php"]
    for index, path in enumerate(paths):
        case(f"unsupported-path-{index:02}", [], dict(failure="unsupported", reason="url"), input_url=HOST + path)
    case("unsupported-host", [], dict(failure="unsupported", reason="url"), input_url=URL.replace("contest.ucup.ac", "ucup.ac"))


if __name__ == "__main__":
    main()
