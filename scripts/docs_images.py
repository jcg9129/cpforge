#!/usr/bin/env python3
"""Generate guide SVGs from real cpf PTYs. Python 3.11+, pyte (see requirements).

No network transport is used: fetch captures replay public synthetic CSES and AtCoder
fixtures. See book/README.md for capture and substitution rules.
"""
from __future__ import annotations

import argparse
import copy
from contextlib import ExitStack
import difflib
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
import xml.etree.ElementTree as ET

from docs_examples import (SUM_GOOD, SUM_BAD, BOUNDS_BAD, WEIRD_GOOD as CPP_GOOD,
                           WEIRD_BAD as CPP_BAD, PRODUCT_GOOD, PRODUCT_BAD,
                           GENERATOR, CHECKER, VALIDATOR, GUESS_GOOD, GUESS_BAD,
                           INTERACTOR, ADAPTIVE_INTERACTOR, GENERATOR_CONFIG, STRESS_CONFIG,
                           INTERACTIVE_CONFIG, ADAPTIVE_CONFIG, CHECKER_CONFIG, SITE_CONFIG,
                           PERSONAL_HEADER, PERSONAL_SOURCE, STAND_IN_INLINER, SUBMIT_CONFIG)

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "book/captures.toml"
OUTPUT = ROOT / "book/src/images/generated"
FIXTURES = ROOT / "book/fixtures"
PROBLEM_CASE = "cses"
REPLAY_CASES = {
    "problem": (PROBLEM_CASE,),
    "product": ("product",),
    "contest": ("abc086", "product"),
    "work-tabs": ("abc086", "product", PROBLEM_CASE),
    "contests-picker": ("contests-picker",),
    "contests-tasks": ("contests-picker", "abc086"),
}
MIN_OUTPUT_LINES = 3
# This is the complete substitution allowlist. No generic hex/number/path rule.
# Group ``value`` is the volatile part; context is never replaced.
DURATION = r"(?:<1 ms|[0-9]+(?:\.[0-9]+)?(?:m [0-9]{2})? ?(?:ms|µs|μs|us|s))"
MEMORY = r"[0-9]+(?:\.[0-9]+)? (?:KiB|MiB|GiB|bytes|B)"
JOB = "20261222120000000-6b1a9c3e4d8fa2c1"
FAILURE_EPOCH = "7a3c9e21b8644f0da6e5128c93bf7402"
CHIP = r"(?: OK  | WA  | RE  | TLE | MLE | OLE | PE  | SC  | CE  | ERR )"
SPINNER = r"[|/\\\-⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]"
GAUGE = r"[#\-▰▱]{8}"
ISO_TIMESTAMP = r"\b[0-9]{4}-[0-9]{2}-[0-9]{2}[T ][0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]+)?(?:Z|[+-][0-9]{2}:[0-9]{2})? *"
SHORT_TIMESTAMP = r"\b[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2} UTC *"
HISTORY_JOB = r"(?P<value>[0-9]{17}-[0-9a-f]{6,16})(?= +[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2})"


def fixed_timestamp(match):
    # Include the following padding: tab-aligned columns must not move when
    # the printed timestamp has a different fractional-second precision.
    return "2026-12-22T12:00:00Z".ljust(len(match[0]))[:len(match[0])]


def fixed_short_timestamp(match):
    return "2026-12-22 12:00 UTC".ljust(len(match[0]))[:len(match[0])]


def fixed_job(index):
    # Vary both the visible history prefix and the six-character UI suffix.
    return f'20261222120000000-{0x6b1a9c3e4c8fa2c0 + index * 0x1000001:016x}'


# Transcript timeline offsets increase down the screen: 431us, 568us, 705us, …
# The counter restarts for every rendered screen, so output stays deterministic.
_OFFSET_STEP = [0]


def transcript_offset(width):
    value = 431 + 137 * _OFFSET_STEP[0]
    _OFFSET_STEP[0] += 1
    return f"{value:>{width}}"


SUBSTITUTIONS = (
    ("job ids", r"(?<![0-9])[0-9]{17}-[0-9a-f]{16}(?![0-9a-f])", JOB),
    ("failure epochs", r"\bf-(?P<value>[0-9a-f]{32})(?![0-9a-f])", FAILURE_EPOCH),
    ("ISO timestamps", ISO_TIMESTAMP, fixed_timestamp),
    ("compact UTC timestamps", SHORT_TIMESTAMP, fixed_short_timestamp),
    ("clipped history job ids", HISTORY_JOB, lambda m: JOB[:len(m['value'])]),
    ("UI short job ids", r"(?<=job )[0-9a-f]{6}\b", JOB[-6:]),
    ("comparison job ids", r"\b[0-9a-f]{6} -> [0-9a-f]{6}\b", "8fa2c1 -> 8fa2c2"),
    ("history detail job suffix", r"[0-9]+ tests \| (?P<value>[0-9a-f]{6})\b", JOB[-6:]),
    ("UI local dates", r"\b[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}\b", "12-22 12:00:00"),
    ("submission version ids", r"\bv-[0-9]{8}T[0-9]{9}Z-[0-9a-f]{8}\b", "v-20261223T120000000Z-1a2b3c4d"),
    ("last run age", rf"last run {CHIP} \| (?P<value>just now|[0-9]+ (?:min|h|d) ago)", "2 min ago"),
)
# Explicit display contexts distinguish measurements from limits and test bytes.
METRICS = (
    ("detail wall time", rf"\btime (?P<value>{DURATION})(?= /| \(local stop | \(judge limit )", "12 ms"),
    ("detail memory", rf"\bmemory (?P<value>{MEMORY})", "14.0 MiB"),
    ("transcript gaps", rf"\bgap (?P<value>{DURATION})", "1 ms"),
    ("formatted transcript offsets", r"[ !]\+(?P<value> *(?:<1 ms|[0-9]+(?:\.[0-9]+)? (?:ms|s)|[0-9]+m [0-9]{2}s))(?= +)", lambda m: "1 ms".rjust(len(m['value']))),
    ("transcript offsets", r"[ !]\+(?P<value> *[0-9]+)us", lambda m: transcript_offset(len(m['value']))),
    ("transcript duration", rf"[0-9]+ chunks \| (?P<value>{DURATION})", "12 ms"),
    ("interactive session duration", rf"\| S [^|]+\| I [^|]+\| (?P<value>{DURATION})", "12 ms"),
    ("test table time", rf"{CHIP} (?P<value> *{DURATION}) (?={GAUGE} )", "  12 ms"),
    ("history time", rf"[0-9]+/[0-9]+ +(?P<value>{DURATION})", "12 ms"),
    ("live elapsed", rf"[0-9]+ / [0-9]+ tests \| (?P<value>{DURATION})", "125 ms"),
    ("live run time", rf"  {SPINNER}  (?P<value>{DURATION}) (?={GAUGE} )", "125 ms"),
    # The UI right-aligns the time after the mark; fix the whole padded field.
    ("live finished run time", rf"(?:✓|✗)(?P<value> +{DURATION})  \[", "    12 ms"),
    ("live spinner", rf"  (?P<value>{SPINNER})  (?=125 ms )", lambda m: "⠋" if ord(m['value']) > 127 else "|"),
    ("time bars", rf"(?:{CHIP} +|  {SPINNER}  ){DURATION} (?P<value>{GAUGE}) ", lambda m: "▰▱▱▱▱▱▱▱" if "▱" in m['value'] or "▰" in m['value'] else "#-------"),
    ("CLI test wall time", rf"^\S+  (?:OK|WA|RE|TLE|MLE|OLE|PE|SC|UNCHECKED) +(?P<value>{DURATION})(?=  | *$)", "12 ms"),
    ("CLI test memory", rf"^\S+  (?:OK|WA|RE|TLE|MLE|OLE|PE|SC|UNCHECKED) +{DURATION}  (?P<value>{MEMORY})", "3.1 MiB"),
    ("clean stress elapsed", rf"no failure in [0-9]+ iterations \(seeds [0-9]+–[0-9]+, (?P<value>{DURATION})\)", "3.20 s"),
    ("stress elapsed", r"iterations from seed [0-9]+ in (?P<value>[0-9]+\.[0-9]{3})s", "0.125"),
    ("stress role wall times", r"(?:generator|brute|candidate): [0-9]+ runs, wall min/max/total (?P<value>[0-9]+/[0-9]+/[0-9]+) us", "12000/12000/12000"),
    ("retained binary bytes", r"failures: [0-9]+ saved, [0-9]+ promoted, [0-9]+ not saved, (?P<value>[0-9]+) binaries bytes", "768"),
    ("build cache bytes", r"build cache size: (?P<value>[0-9]+) bytes", "32768"),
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
# A light terminal for captures that set `terminal = "light"`.
LIGHT_ANSI = {
    "black": "#24292f", "red": "#cf222e", "green": "#116329",
    "brown": "#9a6700", "blue": "#0969da", "magenta": "#8250df",
    "cyan": "#1b7c83", "white": "#6e7781",
    "brightblack": "#57606a", "brightred": "#a40e26",
    "brightgreen": "#1a7f37", "brightbrown": "#633c01",
    "brightblue": "#218bff", "brightmagenta": "#a475f9",
    "brightcyan": "#3192aa", "brightwhite": "#ffffff",
}
LIGHT_FG, LIGHT_BG = "#24292f", "#ffffff"
# pyte resolves the 16 indexed colors (`38;5;0`-`15`, which crossterm emits
# for named colors) to these xterm values. A light terminal remaps them to
# its own palette, so the light scheme does too; RGB values stay as given.
XTERM_16 = ("000000", "cd0000", "00cd00", "cdcd00", "0000ee", "cd00cd", "00cdcd", "e5e5e5",
            "7f7f7f", "ff0000", "00ff00", "ffff00", "5c5cff", "ff00ff", "00ffff", "ffffff")
LIGHT_INDEXED = dict(zip(XTERM_16, LIGHT_ANSI.values()))
SCHEMES = {"dark": (ANSI, FG, BG), "light": (LIGHT_ANSI, LIGHT_FG, LIGHT_BG)}


def colour(value: str, default: str, ansi=ANSI) -> str:
    if value == "default":
        return default
    if value in ansi:
        return ansi[value]
    # pyte resolves indexed (256) and truecolour SGR to six hex digits.
    if re.fullmatch(r"[0-9a-fA-F]{6}", value):
        if ansi is LIGHT_ANSI and value.lower() in LIGHT_INDEXED:
            return LIGHT_INDEXED[value.lower()]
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
    # Unicode pane borders occupy fixed columns even when a path or inline
    # measurement in the preceding pane becomes shorter.
    borders = [i for i, cell in enumerate(cells[:-1]) if cell.data == "│"]
    if borders:
        result, start = [], 0
        for end in borders + [len(cells) - 1]:
            result.extend(normalise_cells(cells[start:end + 1], replacements,
                                          metrics=metrics, job_ids=job_ids))
            start = end + 1
        return result
    if not cells:
        return cells
    # One matching character per terminal cell, including wide continuations.
    # Keep full graphemes on the cells used for SVG text.
    text = "".join(c.data[:1] or " " for c in cells)
    rules = [("temp path", re.escape(old), new) for old, new in replacements]
    for old, new in job_ids:
        rules.append(("job mapping", re.escape(old), new))
        suffix, fixed = old[-6:], new[-6:]
        rules += [("UI job mapping", rf"(?<=job ){suffix}\b", fixed),
                  ("comparison older", rf"\b{suffix}(?= -> )", fixed),
                  ("comparison newer", rf"(?<= -> ){suffix}\b", fixed),
                  ("history detail mapping", rf"[0-9]+ tests \| (?P<value>{suffix})\b", fixed)]
    if job_ids:
        rules.append(("history job mapping", HISTORY_JOB,
                      lambda m: next((new[:len(m['value'])] for old, new in job_ids
                                      if old.startswith(m['value'])), m['value'])))
    mapped = {"job ids", "UI short job ids", "comparison job ids",
              "clipped history job ids", "history detail job suffix"} if job_ids else set()
    rules += [rule for rule in SUBSTITUTIONS if rule[0] not in mapped]
    if metrics:
        rules += list(METRICS)
    width = len(cells)
    # The Live heading's progress gauge fills the width left by the elapsed
    # label, so its length follows the measured time. Rebuild it from the
    # actual done/total counts at the fixed label width.
    live = re.fullmatch(rf"(?P<gauge>[-#▰▱]+) +(?P<label>(?P<done>[0-9]+) / (?P<total>[0-9]+) tests \| )(?P<time>{DURATION}) *", text)
    if metrics and live:
        label = live['label'] + '125 ms'
        length = width - len(label) - 1
        filled = length * int(live['done']) // max(int(live['total']), 1)
        full, empty = ("▰", "▱") if "▰" in live['gauge'] or "▱" in live['gauge'] else ("#", "-")
        value = full * filled + empty * (length - filled) + ' ' + label
        return [cells[min(i, len(cells) - 1)]._replace(data=char) for i, char in enumerate(value)]
    # Do not shift a pane's final border when an inline measurement shrinks.
    border = cells[-1] if cells and cells[-1].data in ("|", "│") else None
    if border:
        cells.pop()
        text = text[:-1]
    if not cells:
        return [border] if border else []
    blank = cells[-1]._replace(data=" ")
    for _, pattern, replacement in rules:
        for match in reversed(list(re.finditer(pattern, text))):
            start, end = match.span("value") if "value" in match.re.groupindex else match.span()
            value = replacement(match) if callable(replacement) else replacement
            new = [cells[start]._replace(data=char) for char in value]
            cells[start:end] = new
            text = text[:start] + value + text[end:]
    available = width - bool(border)
    cells = cells[:available] + [blank] * max(0, available - len(cells))
    if border:
        cells.append(border)
    return cells


def render(screen, title, *, metrics=True, replacements=(), job_ids=(), trim=False, terminal="dark") -> str:
    """Render cells, including styled spaces; no fonts, JS or linked resources."""
    ansi, FG, BG = SCHEMES[terminal]
    cell_w, cell_h, margin, bar = 9, 19, 16, 38
    cells = [screen.buffer[y][x] for y in range(screen.lines) for x in range(screen.columns)]
    # Command listings can wrap an ISO timestamp across PTY rows. Match it
    # across cells before processing individual rows, retaining column widths.
    text = ''.join(cell.data[:1] or ' ' for cell in cells)
    for pattern, replacement in ((ISO_TIMESTAMP, fixed_timestamp), (SHORT_TIMESTAMP, fixed_short_timestamp)):
        for match in re.finditer(pattern, text):
            for i, char in enumerate(replacement(match), match.start()):
                cells[i] = cells[i]._replace(data=char)
    _OFFSET_STEP[0] = 0
    rows = [normalise_cells(cells[y * screen.columns:(y + 1) * screen.columns],
                            replacements, metrics=metrics, job_ids=job_ids)
            for y in range(screen.lines)]
    if trim:
        # Styled spaces can be visible. Only discard genuinely empty bottom rows.
        while len(rows) > MIN_OUTPUT_LINES and all(
                cell.data in ("", " ") and not cell.underscore
                and colour(cell.fg if cell.reverse else cell.bg, FG if cell.reverse else BG, ansi) == BG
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
            fg, bg = colour(cell.fg, FG, ansi), colour(cell.bg, BG, ansi)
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
                span = 2 if x + 1 < len(cells) and not cells[x + 1].data else 1
                foregrounds.append(f'<text x="{px}" y="{py + 15}" fill="{fg}"{attrs} textLength="{span * cell_w}" lengthAdjust="spacingAndGlyphs" xml:space="preserve">{html.escape(cell.data)}</text>')
        # A wide glyph spans its continuation cell. Paint that background
        # before text so the second cell cannot erase half of the glyph.
        out.extend(backgrounds)
        out.extend(foregrounds)
    out += ["</g>", "</svg>", ""]
    return "\n".join(out)


class Terminal:
    def __init__(self, command, cwd, env, columns, lines):
        import pyte

        self.screen = pyte.Screen(columns, lines)
        self.stream = pyte.ByteStream(self.screen)
        self.raw = bytearray()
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
                self.raw.extend(data)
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
                    self.read(0.2)
                    if self.status is None and "[ Apply ]" in "\n".join(self.screen.display):
                        self.send("\r")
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
    if recipe == "ui-archive-confirm":
        work = setup("ui", root, cpf, env)
        archive = root / "archive"
        archive.mkdir()
        config = Path(env["XDG_CONFIG_HOME"]) / "cpforge/config.toml"
        with config.open("a") as file:
            file.write("\n[archive]\nroots = [" + json.dumps(str(archive)) + "]\ncleanup = \"quarantine\"\n")
        return work
    if recipe == "ui-light":
        work = setup("ui", root, cpf, env)
        write(work, "light-user.toml", 'schema = 1\ndefault_language = "cpp"\n[ui.theme]\npreset = "light"\n')
        return work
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
    if recipe == "selection":
        for site, native, title in (("cses", "1068", "Weird Algorithm"),
                                    ("timus", "1068", "Sum"),
                                    ("atcoder", "abc086_a", "Product")):
            write(work, f"problems/{site}/{native}/problem.toml",
                  f'schema=1\n[problem]\nid="{site}:{native}"\ntitle="{title}"\nstatus="new"\ntags=["practice"]\n')
        return work
    # Match the quick start's one-time setting, preserving init's workspace config.
    config = Path(env["XDG_CONFIG_HOME"]) / "cpforge"
    write(config, "config.toml", 'schema = 1\ndefault_language = "cpp"\n')
    if recipe == "ui-work-tabs":
        # Replay cursors are per process; each fetch must consume its own exact
        # exchanges. Later commands and the UI get an empty, network-denying replay.
        write(root, "replay.json", json.dumps(replay_exchanges("contest")))
        run(cpf, env, work, "fetch", "https://atcoder.jp/contests/abc086", "--only", "A")
        write(root, "replay.json", json.dumps(replay_exchanges("problem")))
        run(cpf, env, work, "fetch", "https://cses.fi/problemset/task/1068")
        write(root, "replay.json", "[]")
        product = work / "problems/atcoder/abc086_a"
        write(product, "main.cpp", PRODUCT_GOOD)
        write(product, "brute.cpp", PRODUCT_GOOD)
        # Seed 5 completes normally. The next iteration pauses so that the
        # capture can observe genuine, stable progress with a live child.
        generator = '#include <chrono>\n#include <thread>\n' + GENERATOR.replace(
            '    unsigned size =',
            '    if (std::stoull(argv[2]) != 5)\n'
            '        std::this_thread::sleep_for(std::chrono::seconds(30));\n'
            '    unsigned size =')
        write(product, "gen.cpp", generator)
        with (work / "cpforge.toml").open("a") as file:
            file.write("\n" + GENERATOR_CONFIG)
        with (product / "problem.toml").open("a") as file:
            file.write("\n" + STRESS_CONFIG.replace(
                'language = "cpp-gen"', 'language = "cpp-gen", deadline_s = 60'))
        write(work, "problems/cses/1068/main.cpp", CPP_GOOD)
        run(cpf, env, work, "--problem", "cses:1068", "test")
        # Warm the real stress builds without reaching the paused iteration.
        run(cpf, env, work, "--problem", "atcoder:abc086_a", "stress",
            "--seed", "5", "--iterations", "1")
        run(cpf, env, work, "mark", "atcoder:abc086_a", "solved")
        run(cpf, env, work, "tabs", "add", "atcoder:abc086_a", "cses:1068")
        run(cpf, env, work, "tabs", "add", "--contest", "https://atcoder.jp/contests/abc086")
        return work
    if recipe == "debug":
        run(cpf, env, work, "add", "bounds", "--language", "cpp")
        run(cpf, env, work, "switch", "bounds")
        problem = work / "problems/local/bounds"
        write(problem, "main.cpp", BOUNDS_BAD)
        write(work, "empty.in", "")
        write(work, "zero.out", "0\n")
        run(cpf, env, work, "test", "add", "--input", "empty.in", "--answer", "zero.out")
        return work
    if recipe == "active-link":
        with (work / "cpforge.toml").open("a") as file:
            file.write('\n[workspace]\nactive = "active"\n')
        for name in ("sum", "other"):
            run(cpf, env, work, "add", name, "--language", "cpp")
            write(work, f"problems/local/{name}/main.cpp", SUM_GOOD)
        return work
    if recipe == "sites":
        with (config / "config.toml").open("a") as file:
            file.write(SITE_CONFIG)
        # Real offline placeholder creation makes no HTTP requests.
        for url in ("https://codeforces.com/problemset/problem/1950/A",
                    "https://atcoder.jp/contests/abc086/tasks/abc086_a"):
            run(cpf, env, work, "fetch", url, "--offline", "--create-on-failure", expected=9)
        return work
    if recipe.startswith("quick"):
        run(cpf, env, work, "fetch", "https://cses.fi/problemset/task/1068", "--switch")
        problem = work / "problems/cses/1068"
        write(problem, "main.cpp", CPP_BAD if recipe == "quick-bad" else CPP_GOOD)
        return work
    stress = recipe.startswith("stress") or recipe == "ui-stress"
    interactive = recipe.startswith("interactive") or recipe == "ui-transcript"
    if stress:
        run(cpf, env, work, "fetch", "https://atcoder.jp/contests/abc086/tasks/abc086_a")
        run(cpf, env, work, "switch", "atcoder:abc086_a")
        problem = work / "problems/atcoder/abc086_a"
        write(problem, "main.cpp", PRODUCT_BAD)
        write(problem, "gen.cpp", GENERATOR)
        write(problem, "brute.cpp", PRODUCT_GOOD)
        with (work / "cpforge.toml").open("a") as file:
            file.write("\n" + GENERATOR_CONFIG)
        with (problem / "problem.toml").open("a") as file:
            file.write("\n" + STRESS_CONFIG)
        if recipe in ("stress-promote", "stress-fixed", "stress-clean", "stress-details", "ui-stress"):
            run(cpf, env, work, "stress", "--seed", "5", "--iterations", "1", "--shrink", expected=1)
            # Use the real saved id; promotion resolves its committed shrunk child.
            failures = sorted((problem / "stress/failures").glob("f-*"))
            original = next(path for path in failures if not path.name.endswith("-s"))
            write(work, "failure-id", original.name)
            if recipe in ("stress-fixed", "stress-clean"):
                run(cpf, env, work, "test", "add", "--from-stress", original.name)
                write(problem, "main.cpp", PRODUCT_GOOD)
        if recipe == "ui-stress":
            run(cpf, env, work, "test")
        return work
    name = "guess" if interactive else "sum"
    run(cpf, env, work, "add", name, "--language", "cpp")
    run(cpf, env, work, "switch", name)
    problem = work / "problems/local" / name
    if interactive:
        text = (problem / "problem.toml").read_text()
        text = text.replace('kind = "batch"', 'kind = "interactive"')
        if "kind" not in tomllib.loads(text)["problem"]:
            text = text.replace("[problem]", '[problem]\nkind = "interactive"', 1)
        adaptive = "adaptive" in recipe or recipe == "ui-transcript"
        write(problem, "problem.toml", text + "\n" + (ADAPTIVE_CONFIG if adaptive else INTERACTIVE_CONFIG))
        write(problem, "main.cpp", GUESS_GOOD if recipe.endswith("good") else GUESS_BAD)
        write(problem, "interactor.cpp", ADAPTIVE_INTERACTOR if adaptive else INTERACTOR)
        write(problem, "tests/hidden.in", "100\n")
        if adaptive:
            write(problem, "tests/adaptive.in", "")
            run(cpf, env, problem, "test", "register", "tests/adaptive.in", "--id", "adaptive")
        else:
            write(problem, "tests/midpoint.in", "50\n")
            run(cpf, env, problem, "test", "register", "tests/midpoint.in", "--id", "midpoint")
        if not adaptive and recipe != "interactive-register":
            run(cpf, env, problem, "test", "register", "tests/hidden.in", "--id", "hidden")
        if recipe == "ui-transcript":
            run(cpf, env, work, "test", expected=1)
        return work
    write(problem, "tests/small.in", "1 2\n")
    write(problem, "tests/small.ans", "3\n")
    run(cpf, env, problem, "test", "register", "tests/small.in", "--answer", "tests/small.ans", "--id", "small")
    write(problem, "main.cpp", SUM_BAD if recipe == "ui" else SUM_GOOD)
    if recipe == "submit":
        # Outside the workspace, just like a library installed on this machine.
        write(root, "personal-library/lib.hpp", PERSONAL_HEADER)
        write(root, "inline.py", STAND_IN_INLINER)
        write(problem, "main.cpp", PERSONAL_SOURCE)
        settings = SUBMIT_CONFIG.replace("/home/you", str(root))
        with (config / "config.toml").open("a") as file:
            file.write("\n" + settings)
    if recipe == "checker":
        with (problem / "problem.toml").open("a") as file:
            file.write("\n" + CHECKER_CONFIG)
        write(problem, "checker.cpp", CHECKER)
        write(problem, "validator.cpp", VALIDATOR)
    if recipe.startswith("ui"):
        run(cpf, env, work, "test", expected=1 if recipe == "ui" else 0)
        if recipe == "ui":
            write(problem, "main.cpp", SUM_GOOD)
            run(cpf, env, work, "test")
        if recipe == "ui-live":
            write(problem, "main.cpp", '#include <thread>\n#include <chrono>\n' +
                  SUM_GOOD.replace('    long long a, b;',
                                   '    std::this_thread::sleep_for(std::chrono::seconds(3));\n    long long a, b;'))
    if recipe == "ui-palette":
        for name, title in (("1-a", "Theatre Square"), ("1-b", "Spreadsheets"),
                            ("1-c", "Ancient Berland Circus")):
            run(cpf, env, work, "add", name, "--language", "cpp")
            metadata = work / "problems/local" / name / "problem.toml"
            metadata.write_text(metadata.read_text().replace(
                "[problem]", f'[problem]\ntitle = "{title}"', 1))
    if recipe == "ui-tags":
        run(cpf, env, work, "tag", ".", "greedy")
        run(cpf, env, work, "add", "zz-tags")
        run(cpf, env, work, "tag", "zz-tags", "dp")
    return work


def captures():
    data = tomllib.loads(MANIFEST.read_text())
    items = data["capture"]
    ids = [item["id"] for item in items]
    if len(ids) != len(set(ids)) or any(not re.fullmatch(r"[a-z][a-z0-9-]*", id_) for id_ in ids):
        raise ValueError("capture ids must be unique safe names")
    return items


def invocation(item, work):
    """Resolve a real saved id for execution, with the allowlisted epoch in titles."""
    command = item["command"]
    cwd = item.get("cwd", ".")
    title = item.get("title", command)
    if "FAILURE" in command or "FAILURE" in cwd:
        failure = (work / "failure-id").read_text().strip()
        if not re.fullmatch(r"f-[0-9a-f]{32}-[0-9]+-[0-9]+", failure):
            raise ValueError("capture setup did not record a valid original failure id")
        command = command.replace("FAILURE", failure)
        cwd = cwd.replace("FAILURE", failure)
        stable = re.sub(r"(?<=f-)[0-9a-f]{32}", FAILURE_EPOCH, failure)
        title = title.replace("FAILURE", stable)
    return command, work / cwd, title


def generate(item, cpf, destination):
    # A caller may keep all demo files inside its checkout. The default short
    # path avoids clipping path lines in the standard guide captures.
    with tempfile.TemporaryDirectory(prefix="cpf-docs-", dir=os.environ.get("CPF_DOCS_TEMP_DIR", "/tmp")) as temp:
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
        if item["id"] == "ui-live":
            # Freeze spinner, elapsed layout and time-bar style before drawing;
            # text substitutions cannot repair timing-dependent cell styles.
            env["CPF_UI_CAPTURE"] = "1"
        exchanges = replay_exchanges(item["replay"]) if "replay" in item else []
        write(root, "replay.json", json.dumps(exchanges))
        work = setup(item["setup"], root, cpf, env)
        command, cwd, title = invocation(item, work)
        terminal = Terminal(command, cwd, env, item["columns"], item["lines"])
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
            if not item.get("steps"):
                # CLI diagnostics may wrap a temporary path across rows. Apply
                # this exact allowlisted prefix before emulation so its length
                # cannot change wrapping or leave a random suffix on the next
                # row. UI frames retain their original pane geometry.
                screen = command_screen(terminal.raw, item["columns"], item["lines"], root)
            jobs = sorted(path.name for path in (work / '.cpforge/runs').glob('*')
                          if re.fullmatch(r'[0-9]{17}-[0-9a-f]{16}', path.name))
            job_ids = [(job, fixed_job(index))
                       for index, job in enumerate(jobs, 1)]
            destination.write_text(render(screen, title,
                                          replacements=[(str(root), "/tmp/cpf-demo")],
                                          job_ids=job_ids,
                                          trim=not bool(item.get("steps")),
                                          metrics=item.get("metrics", True),
                                          terminal=item.get("terminal", "dark")), encoding="utf-8")
        finally:
            terminal.close(ui=bool(item.get("steps")))


def command_screen(raw, columns, lines, root):
    import pyte

    screen = pyte.Screen(columns, lines)
    stream = pyte.ByteStream(screen)
    stream.feed(bytes(raw).replace(os.fsencode(root), b"/tmp/cpf-demo"))
    return screen


def screen_text(svg):
    """Recover rows at their cell positions for a useful, bounded CI diff."""
    rows = {}
    for node in ET.fromstring(svg).iter('{http://www.w3.org/2000/svg}text'):
        y = int(node.get('y'))
        if y < 54:  # window title
            continue
        column = (int(node.get('x')) - 16) // 9
        row = rows.setdefault((y - 69) // 19, {})
        row[column] = node.text or ''
        for continuation in range(1, int(node.get('textLength', '9')) // 9):
            row[column + continuation] = ''
    return [''.join(row.get(x, ' ') for x in range(max(row, default=-1) + 1)).rstrip()
            for row in (rows.get(y, {}) for y in range(max(rows, default=-1) + 1))]


def compare_captures(first, second, ids):
    """Compare SVG bytes, reporting ids and at most 40 lines of screen diff."""
    different = []
    for id_ in ids:
        paths = [directory / f'{id_}.svg' for directory in (first, second)]
        values = [path.read_bytes() if path.is_file() else None for path in paths]
        if values[0] == values[1]:
            continue
        different.append(id_)
        print(f'non-deterministic capture: {id_}', file=sys.stderr)
        if None in values:
            print('  capture missing from one generation', file=sys.stderr)
            continue
        diff = list(difflib.unified_diff(*(screen_text(value) for value in values),
                                       fromfile=f'first/{id_}', tofile=f'second/{id_}',
                                       n=2, lineterm=''))
        print('\n'.join(line[:240] for line in diff[:40]) if diff else
              '  SVG styling or geometry differs; screen text is identical', file=sys.stderr)
        if len(diff) > 40:
            print('  (diff truncated)', file=sys.stderr)
    if different:
        print('non-deterministic SVGs: ' + ', '.join(different), file=sys.stderr)
    return different


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpf", type=Path, required=True)
    parser.add_argument("--only", nargs="+", default=[])
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--check-determinism", action="store_true",
                        help="capture twice in temporary directories and compare before --check")
    args = parser.parse_args(argv)
    cpf = args.cpf.resolve(strict=True)
    items = captures()
    unknown = set(args.only) - {item["id"] for item in items}
    if unknown:
        parser.error("unknown capture ids: " + ", ".join(sorted(unknown)))
    items = [item for item in items if not args.only or item["id"] in args.only]
    failures, changed, different = [], [], []
    with ExitStack() as stack:
        def temporary_output():
            return Path(stack.enter_context(tempfile.TemporaryDirectory(prefix=".docs-rendered-", dir=ROOT)))

        destination = temporary_output() if args.check or args.check_determinism else OUTPUT
        destinations = [destination]
        if args.check_determinism:
            destinations.append(temporary_output())
        for directory in destinations:
            directory.mkdir(parents=True, exist_ok=True)
            for item in items:
                id_ = item["id"]
                path = directory / f"{id_}.svg"
                try:
                    generate(item, cpf, path)
                    print(f"generated: {path.relative_to(ROOT)}", flush=True)
                except Exception as error:
                    failures.append(id_)
                    print(f"{id_}: {error}", file=sys.stderr, flush=True)
        if args.check_determinism:
            different = compare_captures(*destinations, [item['id'] for item in items])
        # A non-deterministic first run cannot be used to judge committed files.
        if args.check and not different:
            if not args.only:
                expected = {item['id'] for item in items}
                changed += ['obsolete:' + path.stem for path in sorted(OUTPUT.glob('*.svg'))
                            if path.stem not in expected]
            for path in sorted(destination.glob('*.svg')):
                if not (OUTPUT / path.name).is_file() or path.read_bytes() != (OUTPUT / path.name).read_bytes():
                    changed.append(path.stem)
            if changed:
                print("stale or missing SVGs: " + ", ".join(changed), file=sys.stderr)
        if (args.check or args.check_determinism) and (changed or failures or different):
            artifact = os.environ.get("CPF_DOCS_ARTIFACT_DIR")
            if artifact:
                target = Path(artifact)
                target.mkdir(parents=True, exist_ok=True)
                for path in destination.glob("*.svg"):
                    shutil.copyfile(path, target / path.name)
                print(f"Generated files for review and commit: {target}", file=sys.stderr)
            if changed:
                print("Copy the docs-images artifact to book/src/images/generated/ and commit it.", file=sys.stderr)
    return 1 if failures or changed or different else 0


if __name__ == "__main__":
    raise SystemExit(main())
