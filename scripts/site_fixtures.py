"""Private fixture delivery. Python 3.11+, standard library only.

Read raw ustar headers: tarfile's reader can consume extension records before
callers see them. Never include input data or exception details in diagnostics.
The builder uses tarfile's USTAR writer, then the very same validator as CI.
"""

import argparse
import datetime
import hashlib
import io
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tarfile
import tomllib
import urllib.request

MAX_ENTRIES = 4096
MAX_TOTAL = 64 * 1024 * 1024
MAX_ARCHIVE = MAX_TOTAL + MAX_ENTRIES * 1024 + 10240
HASH = re.compile(r"[0-9a-f]{64}\Z")
VERSION = re.compile(r"\d{4}-\d{2}-\d{2}\.(0|[1-9][0-9]*)\Z", re.ASCII)
PATH = re.compile(r"[A-Za-z0-9._/-]{1,100}\Z", re.ASCII)
MAX_EXCERPT = 64 * 1024


class FixtureError(Exception):
    """Only constant, public diagnostics belong here."""


def require(condition, message):
    if not condition:
        raise FixtureError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def version_valid(value):
    if not isinstance(value, str) or not VERSION.fullmatch(value):
        return False
    try:
        datetime.date.fromisoformat(value[:10])
        return True
    except ValueError:
        return False


def parse_toml(data):
    try:
        return tomllib.loads(data.decode("utf-8"))
    except (ValueError, UnicodeError):
        raise FixtureError("invalid fixture TOML") from None


def read_bounded(path, limit):
    with path.open("rb") as source:
        data = source.read(limit + 1)
    require(len(data) <= limit, "fixture input exceeds size bound")
    return data


def load_lock(path):
    lock = parse_toml(read_bounded(Path(path), 16 * 1024))
    require("version" in lock, "private fixture corpus not pinned: commit the first reviewed lock")
    require(set(lock) == {"schema", "version", "bundle_sha256", "plaintext_sha256", "cases"}
            and type(lock["schema"]) is int and lock["schema"] == 1
            and version_valid(lock["version"])
            and all(isinstance(lock[k], str) and HASH.fullmatch(lock[k])
                    for k in ("bundle_sha256", "plaintext_sha256"))
            and type(lock["cases"]) is int and 1 <= lock["cases"] < MAX_ENTRIES,
            "invalid private fixture lock")
    return lock


def check_key():
    require(bool(os.environ.get("CPF_SITE_FIXTURES_KEY", "").strip()),
            "private fixture key missing")


def checked_path(value):
    require(isinstance(value, str) and PATH.fullmatch(value) is not None
            and all(part not in ("", ".", "..") for part in value.split("/")),
            "invalid fixture member path")
    return value


def utc_timestamp(value):
    if not isinstance(value, str) or re.fullmatch(
            r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]{1,9})?Z", value) is None:
        return False
    try:
        datetime.datetime.fromisoformat(value)
        return True
    except ValueError:
        return False


def validate_contest_list(record):
    site = record.get("adapter")
    require(site in ("codeforces", "atcoder") and record.get("input") == site,
            "invalid contest_list site")
    require(utc_timestamp(record.get("now")), "invalid contest_list now")
    for key, adapter in (("gym", "codeforces"), ("archive", "atcoder")):
        if key in record:
            require(site == adapter and type(record[key]) is bool, "invalid contest_list flag")
    expected = record.get("expect")
    require(isinstance(expected, dict), "invalid contest_list expectations")
    errors = set(expected) & {"error", "failure"}
    if errors:
        require(len(errors) == 1 and set(expected) <= errors | {"reason"}
                and all(isinstance(value, str) for value in expected.values()),
                "invalid contest_list error expectations")
        return
    require(set(expected) <= {"count", "phases", "fetchable", "entries"},
            "unknown contest_list expectation key")
    for key in ("count", "fetchable"):
        if key in expected:
            require(type(expected[key]) is int and expected[key] >= 0,
                    "invalid contest_list count")
    phases = expected.get("phases", {})
    require(isinstance(phases, dict) and set(phases) <= {"running", "upcoming", "ended"}
            and all(type(value) is int and value >= 0 for value in phases.values()),
            "invalid contest_list phases")
    entries = expected.get("entries", [])
    require(isinstance(entries, list), "invalid contest_list entries")
    for entry in entries:
        require(isinstance(entry, dict) and isinstance(entry.get("identity"), str)
                and set(entry) <= {"identity", "title", "phase", "start",
                                   "duration_seconds", "fetchable", "url"},
                "invalid contest_list entry")
        for key in ("identity", "title", "url"):
            if key in entry:
                require(isinstance(entry[key], str), "invalid contest_list entry field")
        if "phase" in entry:
            require(entry["phase"] in ("running", "upcoming", "ended"),
                    "invalid contest_list entry phase")
        if "start" in entry:
            require(utc_timestamp(entry["start"]), "invalid contest_list entry start")
        if "duration_seconds" in entry:
            require(type(entry["duration_seconds"]) is int and entry["duration_seconds"] >= 0,
                    "invalid contest_list entry duration")
        if "fetchable" in entry:
            require(type(entry["fetchable"]) is bool, "invalid contest_list entry fetchable")


def case_body_limits(record):
    require(record.get("selection") in ("problem", "contest", "section", "contest_list"),
            "invalid fixture selection")
    limit = MAX_EXCERPT
    if record["selection"] == "contest_list":
        validate_contest_list(record)
        # Match the production decoded response caps; listings are full responses.
        limit = (16 if record["adapter"] == "codeforces" else 8) * 1024 * 1024
    exchanges = record.get("exchange", [])
    require(isinstance(exchanges, list), "invalid fixture exchanges")
    limits = {}
    for exchange in exchanges:
        require(isinstance(exchange, dict), "invalid fixture exchange")
        limits[checked_path(exchange.get("body"))] = limit
    return limits


def validate_cases(files):
    for name, data in files.items():
        if not name.endswith("/case.toml"):
            continue
        record = parse_toml(data)
        limits = case_body_limits(record)
        if record["selection"] == "contest_list":
            require(record.get("adapter") == name.split("/")[0], "invalid contest_list adapter")
        for body, limit in limits.items():
            member = f'{name.rsplit("/", 1)[0]}/{body}'
            require(member in files, "fixture body missing")
            require(len(files[member]) <= limit, "fixture body exceeds size bound")


def number(field):
    require(re.fullmatch(rb"[0-7]+\x00? *", field) is not None,
            "invalid ustar number")
    return int(field.rstrip(b"\x00 "), 8)


def cstring(field):
    value, _, tail = field.partition(b"\0")
    require(not any(tail), "invalid ustar string")
    try:
        return value.decode("ascii")
    except UnicodeError:
        raise FixtureError("invalid fixture member path") from None


def validate(data, lock):
    """Complete validation, with no filesystem mutation, before extraction."""
    require(len(data) <= MAX_ARCHIVE, "fixture archive too large")
    require(digest(data) == lock["plaintext_sha256"], "fixture plaintext does not match lock")
    files = {}
    folded = set()
    prefixes = set()
    total = 0
    offset = 0
    while True:
        require(offset + 512 <= len(data), "truncated ustar archive")
        header = data[offset:offset + 512]
        offset += 512
        if not any(header):
            require(len(data) - offset >= 512 and len(data) % 512 == 0
                    and not any(data[offset:]), "invalid ustar end")
            break
        require(len(files) < MAX_ENTRIES, "too many fixture members")
        require(header[257:265] == b"ustar\x0000", "not POSIX ustar")
        require(number(header[148:156]) == sum(header[:148]) + 8 * 32 + sum(header[156:]),
                "invalid ustar checksum")
        require(header[156:157] in (b"0", b"\0"), "fixture member is not a regular file")
        require(not any(header[157:257]) and not any(header[500:512]),
                "ustar link or reserved data forbidden")
        require(number(header[100:108]) == 0o644 and number(header[108:116]) == 0
                and number(header[116:124]) == 0 and number(header[136:148]) == 0,
                "noncanonical ustar metadata")
        short_name = cstring(header[:100])
        prefix = cstring(header[345:500])
        name = checked_path(f"{prefix}/{short_name}" if prefix else short_name)
        key = name.lower()  # Grammar is ASCII; this is precisely ASCII folding.
        parents = ["/".join(key.split("/")[:i]) for i in range(1, len(key.split("/")))]
        require(key not in folded, "duplicate fixture member")
        require(key not in prefixes and not any(p in folded for p in parents),
                "fixture member prefix conflict")
        folded.add(key)
        prefixes.update(parents)
        size = number(header[124:136])
        total += size
        require(total <= MAX_TOTAL, "fixture payload too large")
        end = offset + size
        padded = offset + ((size + 511) // 512) * 512
        require(padded <= len(data), "truncated ustar member")
        require(not any(data[end:padded]), "nonzero ustar padding")
        files[name] = data[offset:end]
        offset = padded
    require(list(files) == sorted(files), "unsorted fixture members")
    require("manifest.toml" in files, "fixture manifest missing")
    manifest = parse_toml(files["manifest.toml"])
    require(set(manifest) == {"schema", "version", "cases", "file"}
            and type(manifest["schema"]) is int and manifest["schema"] == 1,
            "invalid fixture manifest")
    require(manifest["version"] == lock["version"], "fixture version does not match lock")
    require(type(manifest["cases"]) is int and manifest["cases"] == lock["cases"],
            "fixture cases do not match lock")
    listed = {}
    require(isinstance(manifest["file"], list), "invalid fixture file list")
    for entry in manifest["file"]:
        require(isinstance(entry, dict) and set(entry) == {"path", "sha256"},
                "invalid fixture file record")
        name = checked_path(entry["path"])
        require(name != "manifest.toml" and name not in listed
                and isinstance(entry["sha256"], str) and HASH.fullmatch(entry["sha256"]),
                "invalid fixture file record")
        listed[name] = entry["sha256"]
    require(set(files) == {"manifest.toml", *listed}, "fixture member set does not match manifest")
    require(sum(name.split("/")[-1] == "case.toml" for name in listed) == lock["cases"],
            "fixture case count does not match lock")
    for name, expected in listed.items():
        require(digest(files[name]) == expected, "fixture member hash mismatch")
    validate_cases(files)
    return files


def extract(files, target):
    """The target must be fresh. Linux CI uses dirfds and O_NOFOLLOW throughout."""
    require(not any(target.iterdir()), "fixture extraction directory is not empty")
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    root = os.open(target, flags)
    try:
        for name, data in files.items():
            parent = os.dup(root)
            try:
                parts = name.split("/")
                for part in parts[:-1]:
                    try:
                        os.mkdir(part, mode=0o700, dir_fd=parent)
                    except FileExistsError:
                        pass
                    child = os.open(part, flags, dir_fd=parent)
                    os.close(parent)
                    parent = child
                fd = os.open(parts[-1], os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
                             0o600, dir_fd=parent)
                with os.fdopen(fd, "wb") as output:
                    output.write(data)
            finally:
                os.close(parent)
    finally:
        os.close(root)


def build(source, version):
    require(version_valid(version), "invalid fixture version")
    files = {}
    total = 0
    require(source.is_dir() and not source.is_symlink(), "fixture source directory missing")
    for adapter in sorted(source.iterdir()):
        if adapter.name in ("tools", "README.md", "manifest-notes.md"):
            continue
        require(adapter.name in ("atcoder", "cses", "codeforces", "kattis", "yukicoder", "dmoj", "timus", "poj", "ecnu", "infoarena", "dotcpp", "aceptaelreto", "laptrinhonline", "husc", "acmp", "librarychecker", "projecteuler", "qoj", "ucup", "uoj", "usaco", "aoj", "loj", "luogu", "szkopul", "boj", "spoj", "eolymp", "ojuz", "tioj", "ntucpc", "nthu", "nzoi", "codechef", "zerojudge", "algotester", "informatics", "hackerearth", "quera", "koistudy", "jutge", "hackerrank", "toph", "mcpt", "matcom") and adapter.is_dir()
                and not adapter.is_symlink(), "invalid fixture adapter directory")
        for case in sorted(adapter.iterdir()):
            require(case.is_dir() and not case.is_symlink(), "invalid fixture case directory")
            case_file = case / "case.toml"
            require(case_file.is_file() and not case_file.is_symlink(),
                    "fixture case or provenance missing")
            limits = case_body_limits(parse_toml(read_bounded(case_file, MAX_EXCERPT)))
            names = set()
            for entry in sorted(case.rglob("*")):
                mode = entry.lstat().st_mode
                require(stat.S_ISREG(mode) or stat.S_ISDIR(mode),
                        "fixture source is not a regular file")
                relative = entry.relative_to(case).as_posix()
                name = checked_path(f"{adapter.name}/{case.name}/{relative}")
                if stat.S_ISDIR(mode):
                    continue
                limit = limits.get(relative, MAX_EXCERPT)
                require(entry.stat().st_size <= limit,
                        "private fixture file exceeds size bound" if limit != MAX_EXCERPT
                        else "private fixture file exceeds 64 KiB")
                require(len(files) + 1 < MAX_ENTRIES, "too many fixture members")
                total += entry.stat().st_size
                require(total <= MAX_TOTAL, "fixture payload too large")
                files[name] = entry.read_bytes()
                names.add(relative)
            require({"case.toml", "provenance.toml"} <= names, "fixture case or provenance missing")
    cases = sum(name.endswith("/case.toml") for name in files)
    require(cases > 0, "private fixture corpus is empty")
    manifest = f'schema = 1\nversion = "{version}"\ncases = {cases}\n'
    for name, data in sorted(files.items()):
        manifest += f'\n[[file]]\npath = "{name}"\nsha256 = "{digest(data)}"\n'
    files["manifest.toml"] = manifest.encode("utf-8")
    archive = io.BytesIO()
    with tarfile.open(fileobj=archive, mode="w", format=tarfile.USTAR_FORMAT) as writer:
        for name, data in sorted(files.items()):
            entry = tarfile.TarInfo(name)
            entry.size = len(data)
            entry.mode = 0o644
            writer.addfile(entry, io.BytesIO(data))
    data = archive.getvalue()
    lock = {"schema": 1, "version": version, "cases": cases, "plaintext_sha256": digest(data)}
    validate(data, lock)
    return data, lock


def verify_bundle(path, lock):
    require(digest(read_bounded(path, MAX_ARCHIVE + 1024 * 1024)) == lock["bundle_sha256"], "fixture bundle does not match lock")


def download(lock, output, repository):
    require(re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repository) is not None,
            "invalid fixture repository")
    url = (f'https://github.com/{repository}/releases/download/site-fixtures/'
           f'site-fixtures-{lock["version"]}.tar.age')
    # urllib has no credential store and no GitHub token is passed to this step.
    with urllib.request.urlopen(url, timeout=60) as response:
        data = response.read(MAX_ARCHIVE + 1024 * 1024 + 1)
    require(len(data) <= MAX_ARCHIVE + 1024 * 1024, "fixture ciphertext too large")
    require(digest(data) == lock["bundle_sha256"], "fixture bundle does not match lock")
    output.write_bytes(data)


def decrypt(bundle, output):
    check_key()
    # Keep the identity in a pipe, and suppress age diagnostics (untrusted input).
    # /dev/stdin is only the identity; the ciphertext is a separate file.
    result = subprocess.run(["age", "--decrypt", "--identity", "/dev/stdin", str(bundle)],
                            input=os.environ["CPF_SITE_FIXTURES_KEY"].encode(),
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=120)
    require(result.returncode == 0, "private fixture decryption failed")
    require(len(result.stdout) <= MAX_ARCHIVE, "fixture archive too large")
    output.write_bytes(result.stdout)


def check_count(path, cases):
    count = None
    if path.exists():
        try:
            doc = parse_toml(read_bounded(path, 1024))
        except FixtureError:
            doc = {}
        if set(doc) == {"executed"} and type(doc["executed"]) is int and doc["executed"] >= 0:
            count = doc["executed"]
    if count != cases:
        # The harness rewrites `<count>.passed` after every passed case: the
        # number of cases that passed before a failure, never a private path.
        passed = None
        progress = path.with_name(path.name + '.passed')
        if progress.exists():
            try:
                doc = parse_toml(read_bounded(progress, 1024))
                passed = doc.get('executed') if type(doc.get('executed')) is int else None
            except FixtureError:
                passed = None
        detail = f'; {passed} passed before the failing case' if passed is not None else ''
        require(False, f'executed {count if count is not None else "missing"} of {cases} private cases{detail}')
    print(f"executed {count} of {cases} private cases")


def run_harness(lock, root, count):
    count.unlink(missing_ok=True)
    count.with_name(count.name + ".passed").unlink(missing_ok=True)
    # Validate case schemas here too, including a corpus supplied directly to run.
    files = {}
    total = 0
    for path in root.rglob("*"):
        mode = path.lstat().st_mode
        if stat.S_ISDIR(mode):
            continue
        require(stat.S_ISREG(mode), "fixture source is not a regular file")
        require(len(files) < MAX_ENTRIES, "too many fixture members")
        name = checked_path(path.relative_to(root).as_posix())
        files[name] = read_bounded(path, MAX_TOTAL - total)
        total += len(files[name])
    validate_cases(files)
    env = {**os.environ, "CPF_PRIVATE_SITE_FIXTURES": str(root),
           "CPF_PRIVATE_SITE_COUNT": str(count), "RUST_BACKTRACE": "0"}
    # A second boundary: even a compiler or panic diagnostic must not expose a
    # private path/content. The harness also installs a content-free panic hook.
    with open(os.devnull, "wb") as sink:
        result = subprocess.run(["cargo", "test", "--locked", "--lib", "--features", "http-test-hooks",
                                 "sites::fixtures::sites_private", "--", "--exact", "--include-ignored"],
                                env=env, stdout=sink, stderr=sink, timeout=1800)
    check_count(count, lock["cases"])
    require(result.returncode == 0, "private fixture harness failed")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("key", "download", "decrypt", "validate", "run", "build", "lock"))
    parser.add_argument("--lock", type=Path, default=Path("tests/fixtures/site-fixtures.lock"))
    parser.add_argument("--bundle", type=Path)
    parser.add_argument("--archive", type=Path)
    parser.add_argument("--root", type=Path)
    parser.add_argument("--count", type=Path)
    parser.add_argument("--source", type=Path)
    parser.add_argument("--version")
    parser.add_argument("--repository", default=os.environ.get("GITHUB_REPOSITORY", ""))
    args = parser.parse_args(argv)
    try:
        if args.command == "key":
            check_key()
        elif args.command == "build":
            data, _ = build(args.source, args.version)
            args.archive.write_bytes(data)
        elif args.command == "decrypt":
            decrypt(args.bundle, args.archive)
        elif args.command == "lock":
            data, lock = build(args.source, args.version)
            require(digest(args.archive.read_bytes()) == digest(data), "fixture archive changed")
            print(f'schema = 1\nversion = "{lock["version"]}"\n'
                  f'bundle_sha256 = "{digest(args.bundle.read_bytes())}"\n'
                  f'plaintext_sha256 = "{lock["plaintext_sha256"]}"\ncases = {lock["cases"]}')
        else:
            lock = load_lock(args.lock)
            if args.command == "download":
                download(lock, args.bundle, args.repository)
            elif args.command == "validate":
                verify_bundle(args.bundle, lock)
                files = validate(read_bounded(args.archive, MAX_ARCHIVE), lock)
                extract(files, args.root)
            elif args.command == "run":
                run_harness(lock, args.root, args.count)
        return 0
    except FixtureError as error:
        print(str(error), file=sys.stderr)
    except Exception:
        # TOML errors, paths, subprocess output and HTTP exceptions can contain
        # plaintext or credentials. Never interpolate those exceptions.
        print("private fixture operation failed", file=sys.stderr)
    return 1


if __name__ == "__main__":
    sys.exit(main())
