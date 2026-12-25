#!/usr/bin/env python3
"""Rebuild the deterministic, synthetic QOJ replay corpus without network access."""
import hashlib
import json
from pathlib import Path
import struct
import zlib

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "sites" / "qoj"
URL = "https://qoj.ac/problem/1"
DOWNLOAD = "https://qoj.ac/download.php?type=problem&id=1"
CACHED = "https://qoj.ac/cached-downloads/" + "a" * 64 + "/" + "b" * 64
PAGE = '''<!doctype html><h1 class="page-header">#1. Archive Sum</h1>
<div class="uoj-content"><span class="badge">Time Limit: 1 s</span>
<span class="badge">Memory Limit: 256 MB</span><span class="badge">Total points: 100</span></div>
<div id="tab-statement"><iframe id="statements-pdf" src="/problem/1/statement/en.pdf"></iframe></div>
<div id="tab-submit-answer"><form><div class="form-group" id="form-group-answer_code"></div><div class="form-group" id="form-group-answer_code"></div></form></div>
<a href="/download.php?type=problem&amp;id=1">Attachments</a>'''


def archive(entries):
    """Small ZIP writer with explicit malformed-header controls for refusal cases."""
    local, central = bytearray(), bytearray()
    for item in entries:
        name, data = item[:2]
        options = item[2] if len(item) == 3 else {}
        name = name.encode() if isinstance(name, str) else name
        method = options.get("method", 0)
        flags = options.get("flags", 0)
        compressed = data
        if method == 8:
            encoder = zlib.compressobj(wbits=-15)
            compressed = encoder.compress(data) + encoder.flush()
        compressed = options.get("compressed", compressed)
        crc = options.get("crc", zlib.crc32(data))
        size = options.get("size", len(data))
        extra = options.get("extra", b"")
        offset = len(local)
        local_name = options.get("local_name", name)
        local_method = options.get("local_method", method)
        descriptor = flags & 8
        local += struct.pack("<I5H3I2H", 0x04034b50, 20, flags, local_method, 0, 0,
                             0 if descriptor else crc, 0 if descriptor else len(compressed),
                             0 if descriptor else options.get("local_size", size), len(local_name), len(extra))
        local += local_name + extra + compressed
        if descriptor:
            if options.get("descriptor_signature", True):
                local += b"PK\x07\x08"
            local += struct.pack("<3I", options.get("descriptor_crc", crc), len(compressed), size)
        central += struct.pack("<I6H3I5H2I", 0x02014b50, 20, 20, flags, method, 0, 0,
                               crc, len(compressed), size, len(name), len(extra), 0, 0, 0, 0, offset)
        central += name + extra
    return bytes(local + central + struct.pack("<I4H2IH", 0x06054b50, 0, 0, len(entries),
                                               len(entries), len(central), len(local), 0))


def exchange(url, body, status=200, headers=()):
    return (url, body, status, list(headers))


def case(name, page=PAGE, zip_body=None, pairs=None, failure=None, reason=None,
         title="Archive Sum", time=1000, memory=268435456, warnings=(), exchanges=None,
         input_url=URL, kind="batch"):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = f'failure = {json.dumps(failure)}'
        if reason is not None:
            expect += f', reason = {json.dumps(reason)}'
    else:
        limits = []
        if time is not None:
            limits.append(f"time_ms = {time}")
        if memory is not None:
            limits.append(f"memory_bytes = {memory}")
        def side(key, value):
            if isinstance(value, bytes):
                return f'{key}_len = {len(value)}, {key}_sha256 = "{hashlib.sha256(value).hexdigest()}"'
            return f'{key} = {json.dumps(value)}'
        samples = ", ".join("{" + side("input", a) + ", " + side("answer", b) + "}"
                            for a, b in (pairs or []))
        expect = (f'identity = "qoj:1", url = "{URL}", title = {json.dumps(title)}, kind = {json.dumps(kind)}, '
                  f'limits = {{{", ".join(limits)}}}, availability = {{title = true, kind = true, '
                  f'time_ms = {str(time is not None).lower()}, memory_bytes = {str(memory is not None).lower()}}}, '
                  f'warnings = {json.dumps(list(warnings))}, samples = [{samples}]')
    text = f'adapter = "qoj"\ninput = {json.dumps(input_url)}\nselection = "problem"\nexpect = {{{expect}}}\n'
    if exchanges is None:
        exchanges = [exchange(URL, page.encode(), headers=[("Content-Type", "text/html; charset=utf-8")])]
        if zip_body is not None:
            exchanges += [exchange(DOWNLOAD, b"", 302, [("Location", CACHED)]),
                          exchange(CACHED, zip_body, headers=[("Content-Type", "application/zip")])]
    for i, (url, body, status, headers) in enumerate(exchanges):
        body_name = f"body-{i}.bin"
        (directory / body_name).write_bytes(body)
        text += (f'\n[[exchange]]\nurl = {json.dumps(url)}\nconditional = false\nstatus = {status}\n'
                 f'headers = {json.dumps(headers)}\nbody = "{body_name}"\nbody_encoding = "identity"\n')
    (directory / "case.toml").write_text(text, encoding="utf-8", newline="\n")


def main():
    pair = [("ex_1.in", b"1 2\r\n"), ("ex_1.ans", b"3")]
    ordinary = archive(pair)
    case("ordinary", zip_body=ordinary, pairs=[("1 2\r\n", "3")])
    badge = '<span class="badge badge-success">Interactive</span>'
    # Keep these synthetic pages minimal while matching QOJ's badge-row classes.
    badge_page = PAGE.replace('class="badge"', 'class="badge badge-secondary"')
    interactive = badge_page.replace('Total points: 100</span>', 'Total points: 100</span>' + badge)
    case("interactive-badge", page=interactive, kind="interactive", warnings=["interactive_samples_skipped"])
    case("interactive-no-attachments", page=interactive.replace('<a href="/download.php?type=problem&amp;id=1">Attachments</a>', ""),
         kind="interactive", warnings=["interactive_samples_skipped"])
    case("interactive-collapsed", page=interactive.replace('>Interactive</span>', '> \n <b>Interactive</b>\t </span>'),
         kind="interactive", warnings=["interactive_samples_skipped"])
    for name, page in [
        ("green-other-label", interactive.replace('>Interactive</span>', '>Hackable: ✓</span>')),
        ("lowercase-interactive", interactive.replace('>Interactive</span>', '>interactive</span>')),
        ("interactive-other-text", interactive.replace('>Interactive</span>', '>Interactive problem</span>')),
        ("interactive-outside-content", badge_page + badge),
        ("interactive-not-badge", interactive.replace(badge, '<span class="badge-success">Interactive</span>')),
    ]:
        case(name, page=page, zip_body=ordinary, pairs=[("1 2\r\n", "3")])
    for name, page in [
        ("interactive-multi-file", interactive.replace('id="form-group-answer_code"', 'id="form-group-answer_config"', 1)),
        ("interactive-no-answer", interactive.replace('id="form-group-answer_code"', 'id="other"')),
    ]:
        case(name, page=page, failure="unsupported", reason="kind")
    case("interactive-unparsed-limits", page=interactive.replace('1 s', 'unknown s').replace('256 MB', 'unknown MB'),
         kind="interactive", time=None, memory=None,
         warnings=["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}", "interactive_samples_skipped"])
    case("binary-samples", zip_body=archive([("ex_1.in", b"\xff\x00\r\n"), ("ex_1.ans", b"\xfe")]), pairs=[(b"\xff\x00\r\n", b"\xfe")])
    boundary = b"z" * 8388608
    case("sample-cap-boundary", zip_body=archive([("ex_1.in", boundary, {"method": 8}), ("ex_1.ans", b"done")]), pairs=[(boundary, "done")])
    case("challenge-title", failure="challenge", reason="", exchanges=[exchange(URL, b"<title>Just a moment...</title>")])
    for name, entries, pairs in [
        ("numeric-order", [(f"ex_{n}.{ext}", f"{n * scale}\n".encode())
                           for n in (10, 2, 1) for ext, scale in (("in", 1), ("ans", 3))],
         [(f"{n}\n", f"{n * 3}\n") for n in (1, 2, 10)]),
        ("out-subdirectory", [("nested/sample_2.in", b"4"), ("nested/sample_2.out", b"16\r")], [("4", "16\r")]),
        ("deflate", [("ex_1.in", b"5\r\n", {"method": 8}), ("ex_1.ans", b"25\n", {"method": 8})], [("5\r\n", "25\n")]),
        ("descriptor", [("ex_1.in", b"6", {"method": 8, "flags": 8}), ("ex_1.out", b"36", {"flags": 8, "descriptor_signature": False})], [("6", "36")]),
        ("ignored-assets", pair + [("statement.pdf", b"not a PDF"), ("checker.cpp", b"not code"), ("readme.txt", b"text"), ("folder/", b"")], [("1 2\r\n", "3")]),
        ("utf8-names", [("\u4f8b1.in", b"7", {"flags": 2048}), ("\u4f8b1.ans", b"49", {"flags": 2048})], [("7", "49")]),
    ]:
        case(name, zip_body=archive(entries), pairs=pairs)
    for name, entries, reason, failure in [
        ("both-partners", pair + [("ex_1.out", b"4")], "pairing", "parser_failure"),
        ("missing-partner", pair[:1], "pairing", "parser_failure"),
        ("two-stems", pair + [("sample_2.in", b"2"), ("sample_2.ans", b"4")], "pairing", "parser_failure"),
        ("leading-slash-group", pair + [("/ex_2.in", b"2"), ("/ex_2.ans", b"4")], "pairing", "parser_failure"),
        ("two-directories", pair + [("sub/ex_2.in", b"2"), ("sub/ex_2.ans", b"4")], "pairing", "parser_failure"),
        ("duplicate-number", pair + [("ex_01.in", b"8"), ("ex_01.ans", b"64")], "pairing", "parser_failure"),
        ("duplicate-entry", pair + [pair[0]], "pairing", "parser_failure"),
        ("duplicate-partner", pair + [pair[1]], "pairing", "parser_failure"),
        ("65-pairs", [(f"ex_{n}.{ext}", f"{n * scale}".encode()) for n in range(65) for ext, scale in (("in", 1), ("ans", 2))], "pairing", "parser_failure"),
        ("crc-mismatch", [("ex_1.in", b"1", {"crc": 0}), pair[1]], "attachment", "parser_failure"),
        ("descriptor-mismatch", [("ex_1.in", b"1", {"flags": 8, "descriptor_crc": 99}), pair[1]], "attachment", "parser_failure"),
        ("size-mismatch", [("ex_1.in", b"1", {"size": 2}), pair[1]], "attachment", "parser_failure"),
        ("deflate-size-mismatch", [("ex_1.in", b"xyz", {"size": 1, "method": 8}), pair[1]], "attachment", "parser_failure"),
        ("local-size-mismatch", [("ex_1.in", b"1", {"local_size": 99}), pair[1]], "attachment", "parser_failure"),
        ("local-name-mismatch", [("ex_1.in", b"1", {"local_name": b"xx_1.in"}), pair[1]], "attachment", "parser_failure"),
        ("local-method-mismatch", [("ex_1.in", b"1", {"local_method": 8}), pair[1]], "attachment", "parser_failure"),
        ("encrypted", [("ex_1.in", b"1", {"flags": 1}), pair[1]], "attachment", "parser_failure"),
        ("zip64", [("ex_1.in", b"1", {"extra": b"\x01\x00\x00\x00"}), pair[1]], "attachment", "parser_failure"),
        ("bad-method", [("ex_1.in", b"1", {"method": 12}), pair[1]], "attachment", "parser_failure"),
        ("non-ascii-cp437", [(b"\x821.in", b"1"), pair[1]], "attachment", "parser_failure"),
        ("invalid-utf8", [(b"\xff1.in", b"1", {"flags": 2048}), pair[1]], "attachment", "parser_failure"),
        ("too-many-entries", [(f"asset{n}.txt", b"") for n in range(10001)], "attachment", "parser_failure"),
        ("oversize-total", [(f"ex_{n}.{ext}", b"", {"method": 8, "size": 8388608}) for n in range(5) for ext in ("in", "ans")], "sample_too_large", "unsupported"),
        ("oversize-entry", [("ex_1.in", b"bad deflate", {"method": 8, "size": 8388609, "compressed": b"\xff"}), pair[1]], "sample_too_large", "unsupported"),
    ]:
        case(name, zip_body=archive(entries), failure=failure, reason=reason)
    for name, body in [("truncated", ordinary[:-8]), ("not-zip", b"a PDF instead")]:
        case(name, zip_body=body, failure="parser_failure", reason="attachment")
    overlap = bytearray(ordinary)
    first_central = overlap.index(b"PK\x01\x02")
    second_central = overlap.index(b"PK\x01\x02", first_central + 4)
    # Duplicate an identical central entry pointing to the same local header.
    first = overlap[first_central:second_central]
    end = overlap.rindex(b"PK\x05\x06")
    overlap = overlap[:first_central] + first + first + overlap[end:]
    struct.pack_into("<I", overlap, len(overlap) - 10, len(first) * 2)
    case("overlapping", zip_body=bytes(overlap), failure="parser_failure", reason="attachment")
    multi = bytearray(ordinary)
    struct.pack_into("<H", multi, len(multi) - 18, 1)
    case("multi-disk", zip_body=bytes(multi), failure="parser_failure", reason="attachment")
    case("64-pairs", zip_body=archive([(f"ex_{n}.{ext}", f"{n * scale}".encode()) for n in range(64) for ext, scale in (("in", 1), ("ans", 2))]), pairs=[(str(n), str(n * 2)) for n in range(64)])
    case("no-pairs", zip_body=archive([("unrelated.txt", b"ignore")]), warnings=["no_samples"])
    case("descriptor-crc-signature", zip_body=archive(pair + [("ignored.txt", b"ignored", {"flags": 8, "crc": 0x08074b50, "descriptor_signature": False})]), pairs=[("1 2\r\n", "3")])
    case("unselected-never-inflated", zip_body=archive(pair + [("statement.pdf", b"bad", {"method": 8, "size": 0xffffffff - 1, "compressed": b"\xff"})]), pairs=[("1 2\r\n", "3")])
    case("no-attachments", page=PAGE.replace('<a href="/download.php?type=problem&amp;id=1">Attachments</a>', ""), warnings=["no_samples"])
    case("duplicate-attachments", page=PAGE + '<a href="/download.php?type=problem&amp;id=1">Again</a>', warnings=["no_samples"])
    for name, page in [("multi-file", PAGE.replace('id="form-group-answer_code"', 'id="form-group-answer_config"', 1)),
                       ("no-answer", PAGE.replace('id="form-group-answer_code"', 'id="other"'))]:
        case(name, page=page, failure="unsupported", reason="kind")
    for name, old, new in [("title-mismatch", "#1. Archive Sum", "#2. Archive Sum"),
                           ("title-no-prefix", "#1. Archive Sum", "Archive Sum")]:
        case(name, page=PAGE.replace(old, new), zip_body=ordinary, pairs=[("1 2\r\n", "3")], title=new)
    case("decimal-time", page=PAGE.replace("1 s", "0.125 s"), zip_body=ordinary, pairs=[("1 2\r\n", "3")], time=125)
    case("fractional-ms", page=PAGE.replace("1 s", "0.0001 s"), zip_body=ordinary, pairs=[("1 2\r\n", "3")], time=None, warnings=["limits_unparsed{time_ms}"])
    case("unparsed-memory", page=PAGE.replace("256 MB", "unknown MB"), zip_body=ordinary, pairs=[("1 2\r\n", "3")], memory=None, warnings=["limits_unparsed{memory_bytes}"])
    for marker in ("page-header", "uoj-content", "tab-statement"):
        case("missing-" + marker, page=PAGE.replace(marker, "other"), failure="unrecognized", reason="markers")
    for marker in ('<h1 class="page-header">duplicate</h1>', '<div class="uoj-content"></div>', '<div id="tab-statement"></div>'):
        token = "title" if "h1" in marker else "content" if "uoj-content" in marker else "statement"
        case("duplicate-" + token, page=PAGE + marker, failure="unrecognized", reason="markers")
    case("404", failure="not_found", reason="", exchanges=[exchange(URL, b"missing", 404)])
    case("login", failure="auth_required", reason="", exchanges=[exchange(URL, b"", 302, [("Location", "/login?next=problem")])])
    case("challenge", failure="challenge", reason="", exchanges=[exchange(URL, b"<title>Just a moment...</title>", headers=[("cf-mitigated", "challenge")])])
    page_request = exchange(URL, PAGE.encode())
    for name, target, status in [("redirect-shape", "/download.php?id=1", 302),
                                 ("redirect-offsite", "https://elsewhere.invalid/asset", 302),
                                 ("redirect-status", CACHED, 301)]:
        case(name, failure="unrecognized", reason="redirect", exchanges=[page_request, exchange(DOWNLOAD, b"", status, [("Location", target)])])
    case("second-redirect", failure="unrecognized", reason="redirect", exchanges=[page_request, exchange(DOWNLOAD, b"", 302, [("Location", CACHED)]), exchange(CACHED, b"", 302, [("Location", CACHED)])])
    case("attachment-404", failure="parser_failure", reason="attachment", exchanges=[page_request, exchange(DOWNLOAD, b"", 302, [("Location", CACHED)]), exchange(CACHED, b"missing", 404)])
    case("oversize-body", failure="unsupported", reason="attachment_too_large", exchanges=[page_request, exchange(DOWNLOAD, b"", 302, [("Location", CACHED)]), exchange(CACHED, b"", headers=[("Content-Length", "33554433")])])
    for name, url in [("leading-zero", "https://qoj.ac/problem/01"), ("zero", "https://qoj.ac/problem/0"),
                      ("eight-digits", "https://qoj.ac/problem/12345678"), ("www", "https://www.qoj.ac/problem/1"),
                      ("contest", "https://qoj.ac/contest/1"), ("statistics", URL + "/statistics"),
                      ("statement", URL + "/statement/en"), ("download", DOWNLOAD),
                      ("submission", "https://qoj.ac/submission/1"), ("games", "https://qoj.ac/games/1"),
                      ("hack", "https://qoj.ac/hack/1")]:
        case("unsupported-" + name, input_url=url, failure="unsupported", reason="url", exchanges=[])


if __name__ == "__main__":
    main()
