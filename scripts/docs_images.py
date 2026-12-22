#!/usr/bin/env python3
"""Generate guide SVGs from real cpf PTYs. Python 3.11+, pyte (see requirements).

No network transport is used: fetch captures replay public synthetic CSES
fixtures. See book/README.md for capture and substitution rules.
"""
from __future__ import annotations

import argparse
import copy
import errno
import fcntl
import html
import json
import os
from pathlib import Path
import pty
import re
import select
import shlex
import shutil
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time
import tomllib

import pyte

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "book/captures.toml"
OUTPUT = ROOT / "book/src/images/generated"
FIXTURES = ROOT / "tests/fixtures/sites"
PROBLEM_CASE = "cses/ordinary"
REPLAY_CASES = {
    "problem": (PROBLEM_CASE,),
    "contest": ("cses/contest-list", "cses/contest-task"),
}
MIN_OUTPUT_LINES = 3
# This is the complete substitution allowlist. No generic hex/number/path rule.
# Group ``value`` is the volatile part; context is never replaced.
DURATION = r"[0-9]+(?:\.[0-9]+)?(?:m [0-9]{2})? ?(?:ms|µs|μs|us|s)"
MEMORY = r"[0-9]+(?:\.[0-9]+)? (?:KiB|MiB|GiB|bytes|B)"
SUBSTITUTIONS = (
    ("job ids", r"(?<![0-9])[0-9]{17}-[0-9a-f]{16}(?![0-9a-f])", "20000101000000000-0000000000000000"),
    ("failure epochs", r"f-(?P<value>[0-9a-f]{32})-[0-9]+-[0-9]+(?:-s)?", "0" * 32),
    ("ISO timestamps", r"\b[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:[0-9]{2})?", "2000-01-01T00:00:00Z"),
    ("UI short job ids", r"(?<=job )[0-9a-f]{6}\b", "000000"),
    ("comparison job ids", r"\b[0-9a-f]{6} -> [0-9a-f]{6}\b", "000000 -> 000000"),
    ("UI local dates", r"\b[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}\b", "01-01 00:00:00"),
)
# Explicit display contexts distinguish measurements from limits and test bytes.
METRICS = (
    ("detail wall time", rf"\btime (?P<value>{DURATION}) /", "TIME"),
    ("detail memory", rf"\bmemory (?P<value>{MEMORY})", "MEM"),
    ("transcript gaps", rf"\bgap (?P<value>{DURATION})", "TIME"),
    ("transcript offsets", r"[ !]\+(?P<value> *[0-9]+)us", "     TIME"),
    ("transcript duration", rf"[0-9]+ chunks \| (?P<value>{DURATION})", "TIME"),
    ("test table time", rf"(?: OK  | WA  | RE  | TLE | MLE | OLE | PE  | SC  ) (?P<value> *{DURATION}) (?=[#-]+ )", "   TIME"),
    ("history time", rf"[0-9]+/[0-9]+ +(?P<value>{DURATION})", "TIME"),
    ("live elapsed", rf"[0-9]+ / [0-9]+ tests \| (?P<value>{DURATION})", "TIME"),
    ("live run time", rf"  [|/\\-]  (?P<value>{DURATION}) (?=[#-]+ )", "TIME"),
    ("live spinner", r"  (?P<value>[|/\\-])  (?=TIME )", "*"),
)
ANSI = {
    "black": "#1b1d23", "red": "#e06c75", "green": "#98c379",
    "brown": "#e5c07b", "blue": "#61afef", "magenta": "#c678dd",
    "cyan": "#56b6c2", "white": "#abb2bf",
    "brightblack": "#5c6370", "brightred": "#ff7a85",
    "brightgreen": "#b4e88d", "brightbrown": "#ffdb96",
    "brightblue": "#85c5ff", "brightmagenta": "#df9dff",
    "brightcyan": "#7edce5", "brightwhite": "#ffffff",
}
FG, BG = "#d8dee9", "#1b1d23"


def colour(value: str, default: str) -> str:
    if value == "default":
        return default
    if value in ANSI:
        return ANSI[value]
    # pyte resolves indexed (256) and truecolour SGR to six hex digits.
    if re.fullmatch(r"[0-9a-fA-F]{6}", value):
        return "#" + value.lower()
    raise ValueError(f"unsupported pyte colour: {value!r}")


def normalise_cells(cells, replacements=(), metrics=True, job_ids=()):
    """Substitute only allowlisted fields after terminal emulation.

    Replacement text takes the first replaced cell's style. Keep the final
    border at its original column, padding the remaining blank space. Table
    time fields include their fixed-width numeric padding. No arbitrary
    number, hex, whitespace or error-message substitution is permitted.
    """
    cells = list(cells)
    # One matching character per terminal cell, including wide continuations.
    # Keep full graphemes on the cells used for SVG text.
    text = "".join(c.data[:1] or " " for c in cells)
    rules = [("temp path", re.escape(old), new) for old, new in replacements]
    for old, new in job_ids:
        rules.append(("job mapping", re.escape(old), new))
        suffix, fixed = old[-6:], new[-6:]
        rules += [("UI job mapping", rf"(?<=job ){suffix}\b", fixed),
                  ("comparison older", rf"\b{suffix}(?= -> )", fixed),
                  ("comparison newer", rf"(?<= -> ){suffix}\b", fixed)]
    mapped = {"job ids", "UI short job ids", "comparison job ids"} if job_ids else set()
    rules += [rule for rule in SUBSTITUTIONS if rule[0] not in mapped]
    if metrics:
        rules += list(METRICS)
    width = len(cells)
    # The Live heading's empty progress gauge resizes with the elapsed label.
    # Normalise that dependent width as well, preserving the actual case count.
    live = re.fullmatch(rf"-+ (?P<label>0 / [0-9]+ tests \| )(?P<time>{DURATION}) *", text)
    if metrics and live:
        label = live['label'] + 'TIME'
        value = '-' * (width - len(label) - 1) + ' ' + label
        return [cells[min(i, len(cells) - 1)]._replace(data=char) for i, char in enumerate(value)]
    # Do not shift a pane's final border when an inline measurement shrinks.
    border = cells[-1] if cells and cells[-1].data in ("|", "│") else None
    if border:
        cells.pop()
        text = text[:-1]
    blank = cells[-1]._replace(data=" ")
    for _, pattern, replacement in rules:
        for match in reversed(list(re.finditer(pattern, text))):
            start, end = match.span("value") if "value" in match.re.groupindex else match.span()
            new = [cells[start]._replace(data=char) for char in replacement]
            cells[start:end] = new
            text = text[:start] + replacement + text[end:]
    available = width - bool(border)
    cells = cells[:available] + [blank] * max(0, available - len(cells))
    if border:
        cells.append(border)
    return cells


def render(screen, title, *, metrics=True, replacements=(), job_ids=(), trim=False) -> str:
    """Render cells, including styled spaces; no fonts, JS or linked resources."""
    cell_w, cell_h, margin, bar = 9, 19, 16, 38
    rows = [normalise_cells([screen.buffer[y][x] for x in range(screen.columns)],
                            replacements, metrics=metrics, job_ids=job_ids)
            for y in range(screen.lines)]
    if trim:
        # Styled spaces can be visible. Only discard genuinely empty bottom rows.
        while len(rows) > MIN_OUTPUT_LINES and all(
                cell.data in ("", " ") and not cell.underscore
                and colour(cell.fg if cell.reverse else cell.bg, FG if cell.reverse else BG) == BG
                for cell in rows[-1]):
            rows.pop()
    width = screen.columns * cell_w + 2 * margin
    height = len(rows) * cell_h + 2 * margin + bar
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img" aria-labelledby="title">',
           f'<title id="title">{html.escape(title)}</title>',
           f'<rect width="{width}" height="{height}" rx="10" fill="{BG}"/>',
           f'<path d="M0 38H{width}" stroke="#5c6370"/>',
           '<g font-family="ui-monospace, SFMono-Regular, Consolas, monospace" font-size="14">',
           f'<text x="16" y="25" fill="{FG}">{html.escape(title)}</text>']
    for y, cells in enumerate(rows):
        backgrounds, foregrounds = [], []
        for x, cell in enumerate(cells):
            fg, bg = colour(cell.fg, FG), colour(cell.bg, BG)
            if cell.reverse:
                fg, bg = bg, fg
            px, py = margin + x * cell_w, bar + margin + y * cell_h
            if bg != BG:
                backgrounds.append(f'<rect x="{px}" y="{py}" width="{cell_w}" height="{cell_h}" fill="{bg}"/>')
            if not cell.data:  # background still covers a wide continuation
                continue
            if cell.data != " " or cell.underscore:
                attrs = (' font-weight="bold"' if cell.bold else '')
                attrs += (' text-decoration="underline"' if cell.underscore else '')
                attrs += (' font-style="italic"' if cell.italics else '')
                foregrounds.append(f'<text x="{px}" y="{py + 15}" fill="{fg}"{attrs} xml:space="preserve">{html.escape(cell.data)}</text>')
        # A wide glyph spans its continuation cell. Paint that background
        # before text so the second cell cannot erase half of the glyph.
        out.extend(backgrounds)
        out.extend(foregrounds)
    out += ["</g>", "</svg>", ""]
    return "\n".join(out)


class Terminal:
    def __init__(self, command, cwd, env, columns, lines):
        self.screen = pyte.Screen(columns, lines)
        self.stream = pyte.ByteStream(self.screen)
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            try:
                os.chdir(cwd)
                fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", lines, columns, 0, 0))
                attrs = termios.tcgetattr(0)
                attrs[3] &= ~termios.ECHO
                termios.tcsetattr(0, termios.TCSANOW, attrs)
                os.execvpe("/bin/sh", ["sh", "-c", command], env)
            except BaseException:
                os._exit(127)
        self.status = None
        self.eof = False
        self.last_data = time.monotonic()

    def read(self, timeout=0.05):
        if not self.eof and select.select([self.fd], [], [], timeout)[0]:
            try:
                data = os.read(self.fd, 65536)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                data = b""
            if not data:
                self.eof = True
            else:
                self.stream.feed(data)
                self.last_data = time.monotonic()
                if b"\x1b[6n" in data:
                    os.write(self.fd, f"\x1b[{self.screen.cursor.y+1};{self.screen.cursor.x+1}R".encode())
        if self.status is None:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.status = os.waitstatus_to_exitcode(status)

    def wait(self, text=None, *, timeout=30, absent=(), contains=(), quiet=0.3):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            self.read()
            display = "\n".join(self.screen.display)
            ready = (self.status is not None and self.eof) if text is None else text in display
            if ready and all(word in display for word in contains) and not any(word in display for word in absent):
                if text is None or time.monotonic() - self.last_data >= quiet:
                    return
            if self.status is not None and self.eof:
                break
        raise RuntimeError(f"capture wait failed: text={text!r}, exit={self.status}\n{display}")

    def send(self, keys):
        os.write(self.fd, keys.encode("utf-8"))

    def close(self, ui=False):
        try:
            if ui and self.status is None:
                self.send("\x03")  # cancel a live test before leaving the UI
                deadline = time.monotonic() + 0.5
                while self.status is None and time.monotonic() < deadline:
                    self.read()
                if self.status is None:
                    self.send("\x1b")
                    self.read(0.2)
                    self.send("q")
            deadline = time.monotonic() + 5
            while self.status is None and time.monotonic() < deadline:
                self.read()
            if self.status is None:
                try:
                    os.killpg(self.pid, signal.SIGTERM)
                    time.sleep(0.1)
                    os.killpg(self.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                os.waitpid(self.pid, 0)
        finally:
            os.close(self.fd)


GOOD = "a, b = map(int, input().split())\nprint(a + b)\n"
BAD = GOOD.replace("a + b", "a - b")
CPP_GOOD = """#include <iostream>

int main() {
    long long a, b;
    std::cin >> a >> b;
    std::cout << a + b << '\\n';
}
"""
CPP_BAD = CPP_GOOD.replace("a + b", "a - b")


def fixture_case(relative):
    directory = FIXTURES / relative
    return directory, tomllib.loads((directory / "case.toml").read_text())


def replay_exchanges(kind):
    """Translate only the allowlisted synthetic cases to the HTTP hook format."""
    exchanges = []
    for relative in REPLAY_CASES[kind]:
        directory, case = fixture_case(relative)
        for exchange in case["exchange"]:
            if exchange["body_encoding"] != "identity":
                raise ValueError(f"docs replay requires identity encoding: {relative}")
            wire = {key: exchange[key] for key in
                    ("method", "request_body", "request_language", "url", "conditional", "status", "headers")
                    if key in exchange}
            wire["body_bytes"] = list((directory / exchange["body"]).read_bytes())
            exchanges.append(wire)
    return exchanges


def write(base, relative, value):
    path = base / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(value, encoding="utf-8")


def run(cpf, env, cwd, *args, expected=0):
    result = subprocess.run([str(cpf), *args], env=env, cwd=cwd,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=45)
    if result.returncode != expected:
        raise RuntimeError(f"setup cpf {shlex.join(args)}: exit {result.returncode}\n{result.stdout.decode(errors='replace')}")


def setup(recipe, root, cpf, env):
    """Each capture gets a fresh workspace; only public synthetic pages are read."""
    work = root / "demo"
    work.mkdir()
    if recipe == "empty":
        return work
    run(cpf, env, work, "init")
    if recipe == "saved-html":
        directory, case = fixture_case(PROBLEM_CASE)
        shutil.copyfile(directory / case["exchange"][0]["body"], work / "saved.html")
        return work
    if recipe == "init":
        return work
    if recipe.startswith("quick"):
        # The guide's one-time user setting: C++ for every problem without its own language.
        config = Path(env["XDG_CONFIG_HOME"]) / "cpforge"
        config.mkdir(parents=True, exist_ok=True)
        write(config, "config.toml", 'schema = 1\ndefault_language = "cpp"\n')
        run(cpf, env, work, "fetch", "https://cses.fi/problemset/task/1")
        run(cpf, env, work, "switch", "cses:1")
        problem = work / "problems/cses/1"
        write(problem, "main.cpp", CPP_BAD if recipe == "quick-bad" else CPP_GOOD)
        return work
    else:
        run(cpf, env, work, "add", "sum", "--language", "python")
        run(cpf, env, work, "switch", "sum")
        problem = work / "problems/local/sum"
        # test register only accepts files under the problem's tests/ directory.
        write(problem, "tests/small.in", "1 2\n")
        write(problem, "tests/small.ans", "3\n")
        run(cpf, env, problem, "test", "register", "tests/small.in", "--answer", "tests/small.ans", "--id", "small")
    write(problem, "main.py", BAD if recipe in ("stress", "ui") else GOOD)
    if recipe == "checker":
        with (problem / "problem.toml").open("a") as file:
            file.write('''\n[check]
kind = "checker"
checker = { sources = ["checker.py"], language = "python", profile = "simple" }
validator = { sources = ["validator.py"], language = "python", profile = "simple" }
''')
        write(problem, "checker.py", "import pathlib, sys\nactual = pathlib.Path(sys.argv[2]).read_text().split()\nanswer = pathlib.Path(sys.argv[3]).read_text().split()\nsys.exit(0 if actual == answer else 1)\n")
        write(problem, "validator.py", "import sys\na, b = map(int, sys.stdin.read().split())\nsys.exit(0 if -100 <= a <= 100 and -100 <= b <= 100 else 1)\n")
    if recipe in ("stress", "ui-stress"):
        write(problem, "main.py", BAD)
        write(problem, "gen.py", "import sys\nsize, seed = map(int, sys.argv[1:])\nprint(size, 2)\n")
        write(problem, "brute.py", GOOD)
        with (work / "cpforge.toml").open("a") as file:
            file.write('''\n[languages.generator]
extensions = ["gen"]
build = false
[languages.generator.run]
argv = ["python3", "-B", "{source}", "{size}"]
''')
        with (problem / "problem.toml").open("a") as file:
            file.write('''\n[stress]
generator = { sources = ["gen.py"], language = "generator" }
brute = { sources = ["brute.py"], language = "python" }
size = { min = 1, max = 8 }
shrink_seeds = 0
''')
    if recipe in ("interactive", "ui-transcript"):
        text = (problem / "problem.toml").read_text()
        # Local add records batch as its kind. Change that one metadata value.
        text = text.replace('kind = "batch"', 'kind = "interactive"')
        if "kind" not in tomllib.loads(text)["problem"]:
            text = text.replace("[problem]", '[problem]\nkind = "interactive"', 1)
        write(problem, "problem.toml", text + '''\n[check]
kind = "interactive"
answer = "none"
[check.interactive]
checking = "interactor"
mode = "relay"
interactor = { sources = ["interactor.py"], language = "python", profile = "testlib" }
''')
        write(problem, "main.py", "n = int(input())\nprint(n - 1, flush=True)\n")
        write(problem, "interactor.py", '''import pathlib, sys
print(3, flush=True)
response = sys.stdin.readline().strip()
accepted = response == "3"
outcome = "accepted" if accepted else "wrong-answer"
pathlib.Path(sys.argv[4]).write_text("<result outcome='" + outcome + "'/>")
sys.exit(0 if accepted else 1)
''')
    if recipe.startswith("ui"):
        if recipe == "ui-stress":
            run(cpf, env, work, "stress", "--seed", "1", "--iterations", "1", "--shrink", expected=1)
            run(cpf, env, work, "test", expected=1)
        elif recipe == "ui-transcript":
            run(cpf, env, work, "test", expected=1)
        else:
            run(cpf, env, work, "test", expected=1 if recipe == "ui" else 0)
            if recipe == "ui":
                write(problem, "main.py", GOOD)
                run(cpf, env, work, "test")
            if recipe == "ui-live":
                write(problem, "main.py", "import time\ntime.sleep(3)\n" + GOOD)
    return work


def captures():
    data = tomllib.loads(MANIFEST.read_text())
    items = data["capture"]
    ids = [item["id"] for item in items]
    if len(ids) != len(set(ids)) or any(not re.fullmatch(r"[a-z][a-z0-9-]*", id_) for id_ in ids):
        raise ValueError("capture ids must be unique safe names")
    return items


def generate(item, cpf, destination):
    # /tmp is an explicitly permitted temporary demo path. Its short prefix
    # contains no checkout/user name and fits on the captured UI's path lines.
    with tempfile.TemporaryDirectory(prefix="cpf-docs-", dir="/tmp") as temp:
        root = Path(temp)
        home = root / "home"
        home.mkdir()
        (root / "bin").mkdir()
        (root / "bin/cpf").symlink_to(cpf)
        env = {"PATH": str(root / "bin") + os.pathsep + os.defpath,
               "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"),
               "XDG_CACHE_HOME": str(home / ".cache"), "TMPDIR": str(root),
               "TZ": "UTC", "TERM": "xterm-256color", "COLORTERM": "truecolor",
               "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8",
               "COLUMNS": str(item["columns"]), "LINES": str(item["lines"]),
               # The hooks build refuses requests beyond this exact replay.
               "CPF_HTTP_REPLAY": str(root / "replay.json")}
        exchanges = replay_exchanges(item["replay"]) if "replay" in item else []
        write(root, "replay.json", json.dumps(exchanges))
        work = setup(item["setup"], root, cpf, env)
        command = item["command"]
        terminal = Terminal(command, work / item.get("cwd", "."), env, item["columns"], item["lines"])
        try:
            if item.get("steps"):
                for step in item["steps"]:
                    if "keys" in step:
                        terminal.send(step["keys"])
                    terminal.wait(step["wait"], timeout=step.get("timeout", 30), absent=step.get("absent", []), contains=step.get("contains", []), quiet=step.get("quiet", 0.3))
            else:
                terminal.wait(timeout=item.get("timeout", 45))
                if terminal.status != item.get("exit", 0):
                    raise RuntimeError(f"{item['id']}: expected exit {item.get('exit', 0)}, got {terminal.status}")
            screen = copy.deepcopy(terminal.screen)
            jobs = sorted(path.name for path in (work / '.cpforge/runs').glob('*')
                          if re.fullmatch(r'[0-9]{17}-[0-9a-f]{16}', path.name))
            job_ids = [(job, f'20000101000000000-{index:016x}')
                       for index, job in enumerate(jobs, 1)]
            destination.write_text(render(screen, item.get("title", command),
                                          replacements=[(str(root), "/demo")],
                                          job_ids=job_ids,
                                          trim=not bool(item.get("steps")),
                                          metrics=item.get("metrics", True)), encoding="utf-8")
        finally:
            terminal.close(ui=bool(item.get("steps")))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpf", type=Path, required=True)
    parser.add_argument("--only", nargs="+", default=[])
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args(argv)
    cpf = args.cpf.resolve(strict=True)
    items = captures()
    unknown = set(args.only) - {item["id"] for item in items}
    if unknown:
        parser.error("unknown capture ids: " + ", ".join(sorted(unknown)))
    items = [item for item in items if not args.only or item["id"] in args.only]
    failures, changed = [], []
    if args.check and not args.only:
        expected = {item['id'] for item in items}
        changed += ['obsolete:' + path.stem for path in sorted(OUTPUT.glob('*.svg'))
                    if path.stem not in expected]
    with tempfile.TemporaryDirectory(prefix=".docs-rendered-", dir=ROOT) as temp:
        destination = Path(temp) if args.check else OUTPUT
        destination.mkdir(parents=True, exist_ok=True)
        for item in items:
            id_ = item["id"]
            path = destination / f"{id_}.svg"
            try:
                generate(item, cpf, path)
                if args.check and (not (OUTPUT / path.name).is_file() or path.read_bytes() != (OUTPUT / path.name).read_bytes()):
                    changed.append(id_)
                print(f"generated: {path.relative_to(ROOT)}", flush=True)
            except Exception as error:
                failures.append(id_)
                print(f"{id_}: {error}", file=sys.stderr, flush=True)
        if args.check and (changed or failures):
            print("stale or missing SVGs: " + ", ".join(changed), file=sys.stderr)
            artifact = os.environ.get("CPF_DOCS_ARTIFACT_DIR")
            if artifact:
                target = Path(artifact)
                target.mkdir(parents=True, exist_ok=True)
                for path in destination.glob("*.svg"):
                    shutil.copyfile(path, target / path.name)
                print(f"Generated files for review and commit: {target}", file=sys.stderr)
            print("Copy the docs-images artifact to book/src/images/generated/ and commit it.", file=sys.stderr)
    return 1 if failures or changed else 0


if __name__ == "__main__":
    raise SystemExit(main())
