"""Synthetic, offline delivery checks. No age key, downloads, or Rust builds."""

from contextlib import redirect_stderr, redirect_stdout
import copy
import html
import io
import json
import os
import re
import shutil
from pathlib import Path
import subprocess
import tarfile
import tempfile
import textwrap
import unittest
from unittest.mock import patch

import site_fixtures as fixtures

ROOT = Path(__file__).resolve().parents[1]
VERSION = "2026-12-07.1"
MARKER = "PRIVATE_PLAINTEXT_SENTINEL_5c8d9a"
CASE = "atcoder/example/case.toml"
BODY = "atcoder/example/body-0.html"
PROVENANCE = "atcoder/example/provenance.toml"
PUBLIC_CASE = ROOT / "tests" / "fixtures" / "sites" / "atcoder" / "modern-english"
PROVENANCE_BYTES = (b'source_url="https://atcoder.jp/contests/abc400/tasks/abc400_a"\n'
                    b'retrieval_date="2026-12-07"\nstripped="synthetic"\nreview_date="2026-12-07"\n')
DEFAULT_FILES = {
    CASE: (PUBLIC_CASE / "case.toml").read_bytes(),
    BODY: (PUBLIC_CASE / "body-0.html").read_bytes() + f"<!-- {MARKER} -->".encode(),
    PROVENANCE: PROVENANCE_BYTES,
}


def tar_bytes(entries):
    """Retain the supplied order and literal header types, including attacks."""
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w", format=tarfile.USTAR_FORMAT) as writer:
        for name, body, kind in entries:
            entry = tarfile.TarInfo(name)
            entry.type = kind
            entry.mode = 0o644
            entry.size = len(body)
            if kind in (tarfile.SYMTYPE, tarfile.LNKTYPE):
                entry.linkname = "../../sentinel/untouched"
            writer.addfile(entry, io.BytesIO(body))
    return stream.getvalue()


def manifest(files, version=VERSION, cases=1):
    text = f'schema = 1\nversion = "{version}"\ncases = {cases}\n'
    for name, body in files.items():
        text += f'\n[[file]]\npath = "{name}"\nsha256 = "{fixtures.digest(body)}"\n'
    return text.encode()


def corpus(files=None, listed=None, version=VERSION, cases=1):
    files = files if files is not None else DEFAULT_FILES
    entries = {**files, "manifest.toml": manifest(files if listed is None else listed, version, cases)}
    return tar_bytes([(name, data, tarfile.REGTYPE) for name, data in sorted(entries.items())])


def lock_for(data, **changes):
    return {"schema": 1, "version": VERSION, "cases": 1,
            "bundle_sha256": fixtures.digest(b"ciphertext"),
            "plaintext_sha256": fixtures.digest(data), **changes}


def lock_text(lock):
    return "\n".join(f'{k} = "{v}"' if isinstance(v, str) else f"{k} = {v}"
                     for k, v in lock.items()) + "\n"


class TemporaryTest(unittest.TestCase):
    def setUp(self):
        # This suite also works under a policy forbidding temporary files outside
        # the checkout. TemporaryDirectory removes everything, including failures.
        self.temporary = tempfile.TemporaryDirectory(prefix=".cpf-fixture-test-", dir=ROOT)
        self.addCleanup(self.temporary.cleanup)
        self.base = Path(self.temporary.name)
        self.target = self.base / "target-directory"
        self.target.mkdir()
        self.sentinel = self.base / "sentinel"
        self.sentinel.mkdir()
        (self.sentinel / "untouched").write_bytes(b"unchanged")

    def refuse(self, data, message=None, **changes):
        with self.assertRaises(fixtures.FixtureError) as error:
            files = fixtures.validate(data, lock_for(data, **changes))
            fixtures.extract(files, self.target)
        if message:
            self.assertIn(message, str(error.exception))
        self.assertEqual(list(self.target.iterdir()), [])
        self.assertEqual([(p.name, p.read_bytes()) for p in self.sentinel.iterdir()],
                         [("untouched", b"unchanged")])

    def cli(self, *args):
        output = io.StringIO()
        with redirect_stdout(output), redirect_stderr(output):
            status = fixtures.main(list(args))
        self.assertNotIn(MARKER, output.getvalue())
        return status, output.getvalue()


class ReaderTests(TemporaryTest):
    def test_every_forbidden_path(self):
        for name in ("../x", "/x", "a/../x", "./x", "a/./x", "a//x", "a/", "",
                     "a" * 50 + "/" + "b" * 50, "a\\b", "a:b", "with space", "é", "a\nx"):
            with self.subTest(name=name):
                data = tar_bytes([(name, b"", tarfile.REGTYPE)])
                self.refuse(data)

    def test_every_nonregular_type_and_extension_is_refused(self):
        for kind in (tarfile.SYMTYPE, tarfile.LNKTYPE, tarfile.DIRTYPE, tarfile.CHRTYPE,
                     tarfile.BLKTYPE, tarfile.FIFOTYPE, tarfile.XHDTYPE, tarfile.XGLTYPE,
                     tarfile.GNUTYPE_LONGNAME, tarfile.GNUTYPE_LONGLINK, tarfile.GNUTYPE_SPARSE,
                     b"V", b"7"):
            with self.subTest(kind=kind):
                self.refuse(tar_bytes([("x", b"", kind)]), "not a regular file")

    def test_duplicate_and_ascii_case_folded_duplicates(self):
        for names in (("a", "a"), ("A", "a"), ("dir/A", "DIR/a")):
            with self.subTest(names=names):
                self.refuse(tar_bytes([(n, b"", tarfile.REGTYPE) for n in names]), "duplicate")

    def test_prefix_conflicts_in_both_orders_and_after_ascii_folding(self):
        for names in (("a", "a/b"), ("a/b", "a"), ("A", "a/b"), ("a/b", "A"),
                      ("d/A", "D/a/b"), ("D/a/b", "d/A")):
            with self.subTest(names=names):
                self.refuse(tar_bytes([(n, b"", tarfile.REGTYPE) for n in names]), "prefix conflict")

    def test_4097_members(self):
        self.refuse(tar_bytes([(f"f{i:04}", b"", tarfile.REGTYPE)
                               for i in range(4097)]), "too many")

    def test_64_mib_plus_one_declared_payload(self):
        entry = tarfile.TarInfo("x")
        entry.mode = 0o644
        entry.size = fixtures.MAX_TOTAL + 1
        self.refuse(entry.tobuf(format=tarfile.USTAR_FORMAT) + b"\0" * 1024, "payload too large")

    def test_aggregate_limit_not_just_each_member(self):
        # Two individually bounded members cross the real limit together.
        entry = tarfile.TarInfo("a")
        entry.mode = 0o644
        entry.size = fixtures.MAX_TOTAL
        first = entry.tobuf(format=tarfile.USTAR_FORMAT) + bytes(fixtures.MAX_TOTAL)
        entry.name, entry.size = "b", 1
        data = first + entry.tobuf(format=tarfile.USTAR_FORMAT) + b"\0" * 1536
        self.refuse(data, "payload too large")

    def test_manifest_member_set_and_hash_refusals(self):
        cases = [
            (corpus(listed={k: v for k, v in DEFAULT_FILES.items() if k != BODY}), "member set"),
            (corpus(listed={**DEFAULT_FILES, "missing": b""}), "member set"),
            (corpus(listed={**DEFAULT_FILES, BODY: b"different"}), "hash mismatch"),
            (tar_bytes([("x", b"", tarfile.REGTYPE)]), "manifest missing"),
            (corpus(version="2026-12-06.1"), "version does not match lock"),
            (corpus(cases=2), "cases do not match lock"),
            (corpus(files={BODY: b""}), "case count"),
        ]
        for data, reason in cases:
            with self.subTest(reason=reason):
                self.refuse(data, reason)

    def test_invalid_manifest_and_file_records(self):
        valid = manifest({CASE: b""})
        bad = [MARKER.encode(), b"schema=2", valid.replace(b"schema = 1", b"schema = true"),
               valid.replace(b"cases = 1", b"cases = true"),
               valid + b"\n[[file]]\npath = 'atcoder/example/case.toml'\nsha256 = 'bad'\n",
               valid.replace(b'path = "atcoder/example/case.toml"', b'path = "../x"'),
               valid.replace(b"[[file]]", b"[[file]]\nunknown=1"),
               valid.replace(b"[[file]]", b"file=42\n[[unused]]"),
               valid.replace(b'sha256 = "', b'sha256 = "bad'),
               valid + b"\n[[file]]\npath='manifest.toml'\nsha256='" + b"0" * 64 + b"'\n"]
        for text in bad:
            with self.subTest(text_hash=fixtures.digest(text)):
                self.refuse(tar_bytes([(CASE, b"", tarfile.REGTYPE),
                                       ("manifest.toml", text, tarfile.REGTYPE)]))

    def test_truncated_corrupt_or_noncanonical_ustar(self):
        data = corpus()
        for bad in (b"", data[:511], data[:1024], data[:-512] + b"x" * 512,
                    bytes([data[0] ^ 1]) + data[1:]):
            with self.subTest(length=len(bad)):
                self.refuse(bad)
        for field, value in (("mode", 0o777), ("uid", 1), ("gid", 1), ("mtime", 1)):
            entry = tarfile.TarInfo("x")
            entry.mode = 0o644
            setattr(entry, field, value)
            self.refuse(entry.tobuf(format=tarfile.USTAR_FORMAT) + b"\0" * 1024, "metadata")
        entry = tarfile.TarInfo("x")
        entry.mode = 0o644
        self.refuse(entry.tobuf(format=tarfile.GNU_FORMAT) + b"\0" * 1024, "not POSIX")
        self.refuse(tar_bytes([("z", b"", tarfile.REGTYPE), ("a", b"", tarfile.REGTYPE)]), "unsorted")

    def test_plaintext_hash_is_checked_before_parsing(self):
        self.refuse(corpus(), "plaintext does not match lock", plaintext_sha256="0" * 64)

    @unittest.skipUnless(os.name == "posix", "Linux-only CI extraction uses dirfds")
    def test_valid_archive_extracts_exactly_the_validated_files(self):
        data = corpus()
        files = fixtures.validate(data, lock_for(data))
        fixtures.extract(files, self.target)
        actual = {p.relative_to(self.target).as_posix(): p.read_bytes()
                  for p in self.target.rglob("*") if p.is_file()}
        self.assertEqual(files, actual)
        self.assertEqual((self.target / BODY).read_bytes(), DEFAULT_FILES[BODY])
        with self.assertRaisesRegex(fixtures.FixtureError, "not empty"):
            fixtures.extract(files, self.target)

    @unittest.skipUnless(os.name == "posix", "Linux-only extraction")
    def test_exclusive_create_and_no_link_following(self):
        # Even a race after the initial emptiness check must fail closed.
        (self.target / "escape").symlink_to(self.sentinel, target_is_directory=True)
        with patch.object(Path, "iterdir", return_value=iter(())):
            with self.assertRaises(OSError):
                fixtures.extract({"escape/new": b"never written"}, self.target)
        self.assertEqual(list(p.name for p in self.sentinel.iterdir()), ["untouched"])
        (self.target / "escape").unlink()
        (self.target / "x").symlink_to(self.sentinel / "untouched")
        with patch.object(Path, "iterdir", return_value=iter(())):
            with self.assertRaises(FileExistsError):
                fixtures.extract({"x": b"never written"}, self.target)
        self.assertEqual((self.sentinel / "untouched").read_bytes(), b"unchanged")


class DeliveryTests(TemporaryTest):
    def test_lock_validation_and_unpinned_lock_fail_closed(self):
        path = self.base / "lock"
        path.write_text("schema=1\n")
        with self.assertRaisesRegex(fixtures.FixtureError, "not pinned"):
            fixtures.load_lock(path)
        lock = lock_for(corpus())
        path.write_text(lock_text(lock))
        self.assertEqual(fixtures.load_lock(path), lock)
        for key, value in (("schema", 2), ("version", "../bad"), ("version", "2026-02-30.1"),
                           ("bundle_sha256", "bad"), ("plaintext_sha256", "bad"),
                           ("cases", 0), ("cases", -1), ("cases", 4096), ("extra", 1)):
            path.write_text(lock_text({**lock, key: value}))
            with self.subTest(key=key, value=value), self.assertRaises(fixtures.FixtureError):
                fixtures.load_lock(path)
        for value in ("true", "1.0", '"1"'):
            path.write_text(lock_text(lock).replace("cases = 1", f"cases = {value}"))
            with self.assertRaises(fixtures.FixtureError):
                fixtures.load_lock(path)

    def test_missing_secret_fails_and_never_prints_it(self):
        for value in ("", "   "):
            with patch.dict(os.environ, {"CPF_SITE_FIXTURES_KEY": value}):
                self.assertEqual(self.cli("key"), (1, "private fixture key missing\n"))
        with patch.dict(os.environ, {"CPF_SITE_FIXTURES_KEY": MARKER}):
            self.assertEqual(self.cli("key"), (0, ""))

    def test_anonymous_download_binds_asset_version_and_hash(self):
        lock = lock_for(corpus())
        response = io.BytesIO(b"ciphertext")
        with patch.object(fixtures.urllib.request, "urlopen", return_value=response) as request:
            fixtures.download(lock, self.base / "bundle", "owner/repo")
            url = request.call_args.args[0]
            self.assertEqual(url, f"https://github.com/owner/repo/releases/download/site-fixtures/site-fixtures-{VERSION}.tar.age")
            self.assertEqual(request.call_args.kwargs, {"timeout": 60})
        with patch.object(fixtures.urllib.request, "urlopen", return_value=io.BytesIO(b"another-version")):
            with self.assertRaisesRegex(fixtures.FixtureError, "fixture bundle does not match lock"):
                fixtures.download(lock, self.base / "wrong", "owner/repo")
        self.assertFalse((self.base / "wrong").exists())

    def test_count_missing_shortfall_malformed_and_success(self):
        path = self.base / "count"
        with self.assertRaisesRegex(fixtures.FixtureError, "executed missing of 2 private cases"):
            fixtures.check_count(path, 2)
        for value in ("executed=1", "executed=true", "executed=-1", "executed=2\nextra=1", MARKER):
            path.write_text(value)
            with self.subTest(value=value), self.assertRaises(fixtures.FixtureError):
                fixtures.check_count(path, 2)
        path.write_text("executed=2")
        with redirect_stdout(io.StringIO()) as output:
            fixtures.check_count(path, 2)
        self.assertEqual(output.getvalue(), "executed 2 of 2 private cases\n")

    def test_harness_suppresses_child_output_checks_count_and_exit(self):
        count = self.base / "count"
        count.write_text("executed=999")  # stale count must never pass
        lock = lock_for(corpus(), cases=2)

        def child(args, **kwargs):
            self.assertFalse(count.exists())
            self.assertIn("--include-ignored", args)
            self.assertIn("--locked", args)
            self.assertEqual(kwargs["env"]["CPF_PRIVATE_SITE_FIXTURES"], str(self.target))
            self.assertEqual(kwargs["env"]["CPF_PRIVATE_SITE_COUNT"], str(count))
            self.assertEqual(kwargs["timeout"], 1800)
            # Simulate an otherwise leaky panic diagnostic: it goes to /dev/null.
            kwargs["stdout"].write(MARKER.encode())
            kwargs["stderr"].write(MARKER.encode())
            count.write_text("executed=2")
            return subprocess.CompletedProcess(args, 0)

        with patch.object(fixtures.subprocess, "run", side_effect=child):
            with redirect_stdout(io.StringIO()) as output:
                fixtures.run_harness(lock, self.target, count)
        self.assertNotIn(MARKER, output.getvalue())
        with patch.object(fixtures.subprocess, "run", return_value=subprocess.CompletedProcess([], 0)):
            with self.assertRaisesRegex(fixtures.FixtureError, "executed missing of 2"):
                fixtures.run_harness(lock, self.target, count)
        for executed, code, message in ((1, 0, "executed 1 of 2"), (2, 1, "harness failed")):
            def outcome(*args, **kwargs):
                count.write_text(f"executed={executed}")
                return subprocess.CompletedProcess([], code)
            with patch.object(fixtures.subprocess, "run", side_effect=outcome):
                with redirect_stdout(io.StringIO()), self.assertRaisesRegex(fixtures.FixtureError, message):
                    fixtures.run_harness(lock, self.target, count)

    def test_no_plaintext_in_cli_logs_on_success_or_steps_3_5_8_failure(self):
        data = corpus()
        lock = lock_for(data)
        lock_path, bundle, archive = (self.base / n for n in ("lock", "bundle", "archive"))
        lock_path.write_text(lock_text(lock))
        bundle.write_bytes(b"ciphertext")
        archive.write_bytes(data)
        args = ("validate", "--lock", str(lock_path), "--bundle", str(bundle),
                "--archive", str(archive), "--root", str(self.target))
        bundle.write_bytes(MARKER.encode())
        self.assertEqual(self.cli(*args), (1, "fixture bundle does not match lock\n"))
        bundle.write_bytes(b"ciphertext")
        lock_path.write_text(lock_text({**lock, "version": "2026-12-06.1"}))
        self.assertEqual(self.cli(*args), (1, "fixture version does not match lock\n"))
        archive.write_bytes(tar_bytes([("manifest.toml", MARKER.encode(), tarfile.REGTYPE)]))
        lock_path.write_text(lock_text(lock_for(archive.read_bytes())))
        self.assertEqual(self.cli(*args), (1, "invalid fixture TOML\n"))
        archive.write_bytes(data)
        lock_path.write_text(lock_text(lock))
        if os.name == "posix":
            self.assertEqual(self.cli(*args), (0, ""))
        with patch.object(fixtures.subprocess, "run", return_value=subprocess.CompletedProcess([], 0)):
            self.assertEqual(self.cli("run", "--lock", str(lock_path), "--root", str(self.target),
                                      "--count", str(self.base / "count")),
                             (1, "executed missing of 1 private cases\n"))
        # Exceptions from tools/parsers must not be interpolated either.
        with patch.object(fixtures, "load_lock", side_effect=ValueError(MARKER)):
            self.assertEqual(self.cli(*args), (1, "private fixture operation failed\n"))

    def test_decrypt_only_supplies_identity_via_stdin_and_discards_diagnostics(self):
        with patch.dict(os.environ, {"CPF_SITE_FIXTURES_KEY": MARKER}):
            with patch.object(fixtures.subprocess, "run", return_value=subprocess.CompletedProcess(
                    [], 1, b"", MARKER.encode())) as run:
                self.assertEqual(self.cli("decrypt", "--bundle", str(self.base / "ciphertext"),
                                          "--archive", str(self.base / "archive")),
                                 (1, "private fixture decryption failed\n"))
                self.assertNotIn(MARKER, " ".join(run.call_args.args[0]))
                self.assertEqual(run.call_args.kwargs["input"], MARKER.encode())
        self.assertFalse((self.base / "archive").exists())


class BuilderTests(TemporaryTest):
    def source(self):
        source = self.base / "source"
        case = source / "atcoder" / "example"
        case.mkdir(parents=True)
        public = ROOT / "tests" / "fixtures" / "sites" / "atcoder" / "modern-english"
        for entry in public.iterdir():
            (case / entry.name).write_bytes(entry.read_bytes())
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES)
        return source, case

    def test_codeforces_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "codeforces" / "ordinary"
        case = source / "codeforces" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://codeforces.com/contest/1950/problem/A"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertEqual(files["codeforces/ordinary/body-0.html"],
                         (public / "body-0.html").read_bytes())

    def test_contest_lists_round_trip_through_build_validate_and_lock(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites"
        for adapter, name in (("codeforces", "contest-list"),
                              ("codeforces", "contest-list-gym"),
                              ("codeforces", "contest-list-failed"),
                              ("atcoder", "contest-list"),
                              ("atcoder", "contest-list-archive")):
            case = source / adapter / name
            shutil.copytree(public / adapter / name, case)
            (case / "provenance.toml").write_bytes(PROVENANCE_BYTES)
        data, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 6)
        files = fixtures.validate(data, lock)
        self.assertEqual(files["codeforces/contest-list/body-0.json"],
                         (public / "codeforces/contest-list/body-0.json").read_bytes())
        archive, bundle = self.base / "archive", self.base / "bundle"
        archive.write_bytes(data)
        bundle.write_bytes(b"synthetic ciphertext")
        status, text = self.cli("lock", "--source", str(source), "--version", VERSION,
                                "--archive", str(archive), "--bundle", str(bundle))
        self.assertEqual(status, 0)
        self.assertEqual(fixtures.parse_toml(text.encode())["cases"], 6)
        count = self.base / "count"

        def child(*args, **kwargs):
            count.write_text("executed=6")
            return subprocess.CompletedProcess(args, 0)

        with patch.object(fixtures.subprocess, "run", side_effect=child):
            with redirect_stdout(io.StringIO()):
                fixtures.run_harness(lock, source, count)
        record = source / "codeforces" / "contest-list" / "case.toml"
        # Windows checkouts may use CRLF line endings.
        stripped = re.sub(rb'now = "[^"]*"\r?\n', b"", record.read_bytes())
        self.assertNotEqual(stripped, record.read_bytes())
        record.write_bytes(stripped)
        with patch.object(fixtures.subprocess, "run") as run:
            with self.assertRaisesRegex(fixtures.FixtureError, "now"):
                fixtures.run_harness(lock, source, count)
            run.assert_not_called()

    def test_contest_list_full_response_limits_and_nested_json_body(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites"
        for adapter, cap in (("codeforces", 16), ("atcoder", 8)):
            case = source / adapter / "contest-list"
            shutil.copytree(public / adapter / "contest-list", case)
            (case / "provenance.toml").write_bytes(PROVENANCE_BYTES)
            suffix = "json" if adapter == "codeforces" else "html"
            body = case / f"body-0.{suffix}"
            body.write_bytes(body.read_bytes().ljust(65537, b" "))
            nested = case / "bodies" / body.name
            nested.parent.mkdir()
            body.rename(nested)
            record = case / "case.toml"
            record.write_bytes(record.read_bytes().replace(body.name.encode(),
                                                          f"bodies/{body.name}".encode()))
            data, lock = fixtures.build(source, VERSION)
            files = fixtures.validate(data, lock)
            self.assertEqual(len(files[f"{adapter}/contest-list/bodies/{body.name}"]), 65537)
            with nested.open("wb") as output:
                output.truncate(cap * 1024 * 1024 + 1)
            with self.assertRaisesRegex(fixtures.FixtureError, "size bound"):
                fixtures.build(source, VERSION)
            shutil.rmtree(case)

    def test_szkopul_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "szkopul" / "canonical-bytes"
        case = source / "szkopul" / "canonical-bytes"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES)
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        body = files["szkopul/canonical-bytes/body-0.html"]
        self.assertEqual(body, (public / "body-0.html").read_bytes())
        self.assertIn(b"\r\n", body)

    def test_boj_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "boj" / "canonical-bytes"
        case = source / "boj" / "canonical-bytes"
        case.mkdir(parents=True)
        for path in public.iterdir():
            (case / path.name).write_bytes(path.read_bytes())
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES)
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertIn(b"\r\n", files["boj/canonical-bytes/body-0.html"])

    def test_spoj_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "spoj" / "canonical-bytes"
        case = source / "spoj" / "canonical-bytes"
        case.mkdir(parents=True)
        for path in public.iterdir():
            (case / path.name).write_bytes(path.read_bytes())
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES)
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertIn(b"\r\n", files["spoj/canonical-bytes/body-0.html"])

    def test_luogu_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "luogu" / "final-lf"
        case = source / "luogu" / "final-lf"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://www.luogu.com.cn/problem/P1001"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        body = files["luogu/final-lf/body-0.html"]
        self.assertEqual(body, (public / "body-0.html").read_bytes())
        self.assertIn(b"\r\n", body)

    def test_quera_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "quera" / "ordinary"
        case = source / "quera" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://quera.org/problemset/368743"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        body = files["quera/ordinary/body-0.html"]
        self.assertEqual(body, (public / "body-0.html").read_bytes())
        self.assertIn(b"\\r\\n", body)

    def test_kattis_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "kattis" / "ordinary"
        case = source / "kattis" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://open.kattis.com/problems/pebbles"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertEqual(files["kattis/ordinary/body-0.html"],
                         (public / "body-0.html").read_bytes())

    def test_yukicoder_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "yukicoder" / "ordinary"
        case = source / "yukicoder" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://yukicoder.me/problems/no/123"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertEqual(files["yukicoder/ordinary/body-0.html"],
                         (public / "body-0.html").read_bytes())

    def test_dmoj_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "dmoj" / "ordinary"
        case = source / "dmoj" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://dmoj.ca/problem/sum1"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertEqual(files["dmoj/ordinary/body-0.html"],
                         (public / "body-0.html").read_bytes())

    def test_timus_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "timus" / "ordinary"
        case = source / "timus" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://acm.timus.ru/problem.aspx?space=1&num=1000"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertEqual(files["timus/ordinary/body-0.html"],
                         (public / "body-0.html").read_bytes())

    def test_usaco_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "usaco" / "canonical-bytes"
        case = source / "usaco" / "canonical-bytes"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://usaco.org/index.php?page=viewproblem2&cpid=1444"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertEqual(files["usaco/canonical-bytes/body-0.html"],
                         (public / "body-0.html").read_bytes())

    def test_projecteuler_uses_the_shared_builder_and_validator(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "projecteuler" / "ordinary"
        case = source / "projecteuler" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://projecteuler.net/problem=1"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        self.assertEqual(files["projecteuler/ordinary/body-0.html"],
                         (public / "body-0.html").read_bytes())

    def test_aoj_two_host_case_round_trips_every_body(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "aoj" / "ordinary"
        case = source / "aoj" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://onlinejudge.u-aizu.ac.jp/problems/ITP1_2_A"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        record = fixtures.parse_toml(files["aoj/ordinary/case.toml"])
        self.assertEqual(len(record["exchange"]), 2)
        for exchange in record["exchange"]:
            body = exchange["body"]
            self.assertEqual(files[f"aoj/ordinary/{body}"],
                             (public / body).read_bytes())
        samples = json.loads(files["aoj/ordinary/body-1.json"])
        self.assertEqual(samples[1]["in"], " 1 2\r\n")
        self.assertEqual(samples[1]["out"], "a < b")

    def test_loj_post_and_cr_body_round_trip(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "loj" / "final-lf"
        case = source / "loj" / "final-lf"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a", b"https://loj.ac/p/1"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        record = fixtures.parse_toml(files["loj/final-lf/case.toml"])
        exchange, = record["exchange"]
        self.assertEqual(exchange["method"], "POST")
        self.assertEqual(json.loads(exchange["request_body"])["displayId"], 1)
        self.assertEqual(files["loj/final-lf/body-0.json"], (public / "body-0.json").read_bytes())
        self.assertIn(b"\r\n", files["loj/final-lf/body-0.json"])

    def test_librarychecker_multi_host_case_round_trips_every_body(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "librarychecker" / "ordinary"
        case = source / "librarychecker" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://judge.yosupo.jp/problem/a_plus_b"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        record = fixtures.parse_toml(files["librarychecker/ordinary/case.toml"])
        self.assertEqual(len(record["exchange"]), 7)
        for exchange in record["exchange"]:
            body = exchange["body"]
            self.assertEqual(files[f"librarychecker/ordinary/{body}"],
                             (public / body).read_bytes())
        self.assertEqual(files["librarychecker/ordinary/body-3.bin"], b"3")

    def test_qoj_zip_and_page_round_trip_without_byte_changes(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "qoj" / "ordinary"
        case = source / "qoj" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://qoj.ac/problem/1"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        record = fixtures.parse_toml(files["qoj/ordinary/case.toml"])
        self.assertEqual(len(record["exchange"]), 3)
        for exchange in record["exchange"]:
            body = exchange["body"]
            self.assertEqual(files[f"qoj/ordinary/{body}"], (public / body).read_bytes())
        self.assertTrue(files["qoj/ordinary/body-2.bin"].startswith(b"PK\x03\x04"))

    def test_ucup_dashboard_and_archive_round_trip_without_byte_changes(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "ucup"
        for name in ("ordinary", "contest"):
            case = source / "ucup" / name
            shutil.copytree(public / name, case)
            (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
                b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
                b"https://contest.ucup.ac/contest/4937"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 3)
        files = fixtures.validate(archive, lock)
        for name in ("ordinary", "contest"):
            record = fixtures.parse_toml(files[f"ucup/{name}/case.toml"])
            for exchange in record["exchange"]:
                body = exchange["body"]
                self.assertEqual(files[f"ucup/{name}/{body}"], (public / name / body).read_bytes())
        self.assertTrue(files["ucup/ordinary/body-1.bin"].startswith(b"PK\x03\x04"))

    def test_uoj_zip_and_page_round_trip_without_byte_changes(self):
        source, _ = self.source()
        public = ROOT / "tests" / "fixtures" / "sites" / "uoj" / "ordinary"
        case = source / "uoj" / "ordinary"
        shutil.copytree(public, case)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES.replace(
            b"https://atcoder.jp/contests/abc400/tasks/abc400_a",
            b"https://uoj.ac/problem/1"))
        archive, lock = fixtures.build(source, VERSION)
        self.assertEqual(lock["cases"], 2)
        files = fixtures.validate(archive, lock)
        record = fixtures.parse_toml(files["uoj/ordinary/case.toml"])
        self.assertEqual(len(record["exchange"]), 2)
        for exchange in record["exchange"]:
            body = exchange["body"]
            self.assertEqual(files[f"uoj/ordinary/{body}"], (public / body).read_bytes())
        self.assertTrue(files["uoj/ordinary/body-1.bin"].startswith(b"PK\x03\x04"))

    def test_deterministic_ustar_manifest_and_skipped_notes(self):
        source, case = self.source()
        (source / "tools").mkdir()
        (source / "tools" / "never-read").write_text(MARKER)
        (source / "README.md").write_text(MARKER)
        (source / "manifest-notes.md").write_text(MARKER)
        first, lock = fixtures.build(source, VERSION)
        for entry in case.iterdir():
            os.utime(entry, (12345, 54321))
            entry.chmod(0o600)
        second, second_lock = fixtures.build(source, VERSION)
        self.assertEqual(first, second)
        self.assertEqual(lock, second_lock)
        self.assertNotIn(MARKER.encode(), first)
        self.assertEqual(lock["cases"], 1)
        files = fixtures.validate(first, lock)
        self.assertEqual(set(files), {CASE, BODY, PROVENANCE, "manifest.toml"})
        with tarfile.open(fileobj=io.BytesIO(first)) as reader:
            self.assertEqual(reader.getnames(), sorted(files))
            for entry in reader:
                self.assertTrue(entry.isfile())
                self.assertEqual((entry.mode, entry.uid, entry.gid, entry.mtime), (0o644, 0, 0, 0))
                self.assertEqual(entry.pax_headers, {})

    def test_builder_refuses_missing_provenance_large_files_bad_version_and_links(self):
        source, case = self.source()
        for version in ("bad", "2026-02-30.1", "2026-12-07.1/escape"):
            with self.assertRaisesRegex(fixtures.FixtureError, "invalid fixture version"):
                fixtures.build(source, version)
        (case / "provenance.toml").unlink()
        with self.assertRaisesRegex(fixtures.FixtureError, "provenance missing"):
            fixtures.build(source, VERSION)
        (case / "provenance.toml").write_bytes(PROVENANCE_BYTES)
        (case / "huge").write_bytes(bytes(65537))
        with self.assertRaisesRegex(fixtures.FixtureError, "64 KiB"):
            fixtures.build(source, VERSION)
        (case / "huge").unlink()
        if os.name == "posix":
            (case / "link").symlink_to(case / "case.toml")
            with self.assertRaisesRegex(fixtures.FixtureError, "not a regular file"):
                fixtures.build(source, VERSION)

    def test_lock_output_is_only_reviewable_values(self):
        source, _ = self.source()
        archive, bundle = self.base / "archive", self.base / "bundle"
        status, text = self.cli("build", "--source", str(source), "--version", VERSION,
                                "--archive", str(archive))
        self.assertEqual((status, text), (0, ""))
        bundle.write_bytes(b"ciphertext")
        status, text = self.cli("lock", "--source", str(source), "--version", VERSION,
                                "--archive", str(archive), "--bundle", str(bundle))
        self.assertEqual(status, 0)
        lock_path = self.base / "reviewed-lock"
        lock_path.write_text(text)
        lock = fixtures.load_lock(lock_path)
        self.assertEqual(lock["plaintext_sha256"], fixtures.digest(archive.read_bytes()))
        self.assertEqual(lock["bundle_sha256"], fixtures.digest(bundle.read_bytes()))
        self.assertEqual(set(lock), {"schema", "version", "bundle_sha256", "plaintext_sha256", "cases"})


class UsacoFixtures(unittest.TestCase):
    def test_real_sibling_statement_and_unknown_stub(self):
        root = ROOT / "tests" / "fixtures" / "sites" / "usaco"
        body = (root / "ordinary/body-0.html").read_bytes()
        self.assertIn(b'</h2></div><div align="left" class="problem-text"', body)
        self.assertIn(b'<span id="probtext-text" class="mathjax">', body)
        stub = (root / "not-found/body-0.html").read_bytes()
        self.assertIn(b"<br><script>window.location = 'index.php'</script>", stub)
        legacy = (root / "not-found-legacy/body-0.html").read_bytes()
        self.assertNotIn(b'<script>', legacy)
        self.assertNotIn(b'<br>', legacy)

    def test_unknown_stub_variants(self):
        root = ROOT / "tests" / "fixtures" / "sites" / "usaco"
        for name, failure, scripts, contents in [
            ("not-found-legacy", "not_found", 0, 1),
            ("unknown-two-scripts", "unrecognized", 2, 1),
            ("unknown-script-before-navbar", "unrecognized", 1, 1),
            ("duplicate-content", "unrecognized", 0, 2),
        ]:
            with self.subTest(case=name):
                directory = root / name
                record = fixtures.parse_toml((directory / "case.toml").read_bytes())
                self.assertEqual(record["expect"],
                                 dict(failure=failure, reason="" if failure == "not_found" else "markers"))
                body = (directory / "body-0.html").read_bytes()
                self.assertEqual(body.count(b'<script>'), scripts)
                self.assertEqual(body.count(b'<div class="content">'), contents)
                if name == "unknown-script-before-navbar":
                    self.assertLess(body.index(b'<script>'), body.index(b'<div class="navbar">'))

    def test_statement_layout_expectations(self):
        root = ROOT / "tests" / "fixtures" / "sites" / "usaco"
        ordinary = fixtures.parse_toml((root / "ordinary/case.toml").read_bytes())["expect"]
        for name, boundary in [
            ("nested-statement", b'</h2><div align="left" class="problem-text"'),
            ("different-parents", b'</h2></div></section><main><div align="left" class="problem-text"'),
            ("outside-statement", b'</h2></div><p>Problem details follow.</p><div align="left"'),
        ]:
            with self.subTest(case=name):
                record = fixtures.parse_toml((root / name / "case.toml").read_bytes())
                self.assertEqual(record["expect"], ordinary)
                self.assertIn(boundary, (root / name / "body-0.html").read_bytes())
        record = fixtures.parse_toml((root / "statement-before-panel/case.toml").read_bytes())
        self.assertEqual(record["expect"], dict(failure="unrecognized", reason="markers"))
        body = (root / "statement-before-panel/body-0.html").read_bytes()
        self.assertLess(body.index(b'class="problem-text"'), body.index(b'class="panel"'))

    def test_records_and_exact_sample_bytes(self):
        root = ROOT / "tests" / "fixtures" / "sites" / "usaco"
        cases = sorted(root.glob("*/case.toml"))
        self.assertGreaterEqual(len(cases), 74)
        for path in cases:
            with self.subTest(case=path.parent.name):
                record = fixtures.parse_toml(path.read_bytes())
                self.assertEqual(record["adapter"], "usaco")
                self.assertEqual(record["selection"], "problem")
                exchanges = record.get("exchange", [])
                if path.parent.name.startswith("unsupported-"):
                    self.assertEqual(exchanges, [])
                    self.assertEqual(record["expect"]["failure"], "unsupported")
                    continue
                self.assertEqual(len(exchanges), 1)
                exchange = exchanges[0]
                self.assertEqual(exchange.get("method", "GET"), "GET")
                self.assertRegex(exchange["url"],
                                 r"^https://usaco\.org/index\.php\?page=viewproblem2&cpid=[1-9][0-9]{0,5}$")
                self.assertFalse(exchange["conditional"])
                body = (path.parent / exchange["body"]).read_bytes()
                if "failure" in record["expect"]:
                    continue
                pairs = [(p["input"], p["answer"]) for p in record["expect"]["samples"]]
                self.assertLessEqual(len(pairs), 64)
                self.assertEqual(len(pairs), len(set(pairs)))
                # These minimal synthetic bodies need no HTML error recovery.
                # Independently verify the golden bytes after the §7 rules.
                source = body.decode("utf-8").replace("\r\n", "\n").replace("\r", "\n")
                blocks = re.findall(r'<pre class="(in|out)">(.*?)</pre>', source, re.DOTALL)
                self.assertEqual([kind for kind, _ in blocks], ["in", "out"] * len(pairs))
                actual = []
                for _, text in blocks:
                    text = text.removeprefix("\n")
                    text = html.unescape(text.replace("<br>", "\n"))
                    text = text.replace("\r\n", "\n").replace("\r", "\n").replace("\u00a0", " ")
                    actual.append(text + "\n" if text and not text.endswith("\n") else text)
                self.assertEqual(actual, [side for pair in pairs for side in pair])
        raw = (root / "canonical-bytes" / "body-0.html").read_bytes()
        self.assertIn(b"\r\n", raw)


class PublishLogicTests(TemporaryTest):
    def test_release_is_created_only_if_missing_and_rechecked_before_upload(self):
        workflow = (ROOT / ".github" / "workflows" / "site-fixtures-publish.yml").read_text()
        snippets = re.findall(r"          python -B - <<'PY'\n(.*?)          PY\n", workflow, re.S)
        source = textwrap.dedent(snippets[1])
        mutable = {"tag_name": "site-fixtures", "draft": False, "prerelease": True, "immutable": False}
        for existing in (None, mutable):
            # Include a second page to guard against a release-list truncation.
            (self.base / "releases.json").write_text(json.dumps([[], [existing] if existing else []]))
            with patch.dict(os.environ, {"CPF_SITE_TEMP": str(self.base), "GITHUB_REPOSITORY": "owner/repo"}):
                with patch.object(subprocess, "run") as create:
                    with patch.object(subprocess, "check_output", return_value=json.dumps(mutable).encode()):
                        exec(compile(source, "<fixture-release-step>", "exec"), {})
                    self.assertEqual(create.call_count, 0 if existing else 1)
                    if not existing:
                        self.assertIn("--prerelease", create.call_args.args[0])
        for invalid in ({**mutable, "draft": True}, {**mutable, "prerelease": False},
                        {**mutable, "immutable": True}):
            with patch.dict(os.environ, {"CPF_SITE_TEMP": str(self.base), "GITHUB_REPOSITORY": "owner/repo"}):
                with patch.object(subprocess, "run"), patch.object(
                        subprocess, "check_output", return_value=json.dumps(invalid).encode()):
                    with self.assertRaisesRegex(SystemExit, "published, prerelease and mutable"):
                        exec(compile(source, "<fixture-release-step>", "exec"), {})

    @unittest.skipUnless(shutil.which("bash") and os.name != "nt",
                         "the site-fixtures job runs its Bash steps on Linux only")
    def test_fork_gate_prints_exact_skip_without_any_following_work(self):
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text()
        gate = workflow.split("\n  site-fixtures:\n")[1].split("        run: |\n", 1)[1]
        gate = textwrap.dedent(gate.split("\n      - ", 1)[0])
        output = self.base / "github-output"
        for fork in ("true", "false"):
            result = subprocess.run(["bash", "-e"], input=gate, capture_output=True, text=True,
                                    env={**os.environ, "FORK_PR": fork, "GITHUB_OUTPUT": str(output)})
            self.assertEqual(result.returncode, 0)
            if fork == "true":
                self.assertEqual(result.stdout, "private fixtures skipped: fork PR\n")
                self.assertFalse(output.exists())
            else:
                self.assertEqual(result.stdout, "")
                self.assertEqual(output.read_text(), "required=true\n")


class WorkflowTests(unittest.TestCase):
    def test_fork_gate_key_scope_cleanup_and_no_artifacts(self):
        workflow = (ROOT / ".github" / "workflows" / "ci.yml").read_text()
        job = workflow.split("\n  site-fixtures:\n")[1]
        self.assertIn("private fixtures skipped: fork PR", job)
        self.assertIn("github.event.pull_request.head.repo.full_name != github.repository", job)
        self.assertEqual(job.count("${{ secrets.CPF_SITE_FIXTURES_KEY }}"), 2)
        self.assertNotIn("CPF_NOTES_READ_TOKEN", job)
        self.assertNotIn("GH_TOKEN", job)
        self.assertNotIn("upload-artifact", job)
        self.assertIn("persist-credentials: false", job)
        self.assertIn("contents: read", job)
        self.assertIn("if: always() && steps.corpus.outputs.required == 'true'", job)
        self.assertIn('rm -rf -- "$CPF_SITE_TEMP"', job)
        # Every action and run after the gate is conditional (cleanup is always).
        for block in job.split("\n      - ")[2:]:
            self.assertIn("steps.corpus.outputs.required == 'true'", block)
        self.assertNotIn("pull_request_target", workflow)
        self.assertNotIn("needs: site-fixtures", workflow)

    def test_publish_is_dispatch_only_and_the_only_release_writer(self):
        workflows = ROOT / ".github" / "workflows"
        for path in workflows.glob("*.yml"):
            text = path.read_text()
            if path.name == "release.yml":
                # Only the tag-triggered draft-release job may write releases.
                self.assertEqual(text.count("contents: write"), 1)
                self.assertIn("draft-release:", text)
            elif path.name != "site-fixtures-publish.yml":
                self.assertNotIn("contents: write", text)
        workflow = (workflows / "site-fixtures-publish.yml").read_text()
        self.assertIn("workflow_dispatch:", workflow)
        self.assertNotIn("pull_request", workflow)
        self.assertIn("github.actor == github.repository_owner", workflow)
        self.assertEqual(workflow.count("${{ secrets.CPF_NOTES_READ_TOKEN }}"), 1)
        self.assertNotIn("CPF_SITE_FIXTURES_KEY", workflow)
        self.assertIn("repository: jcg9129/cpforge-notes", workflow)
        self.assertIn("persist-credentials: false", workflow)
        self.assertIn("if: always()", workflow)
        self.assertIn('rm -rf -- "$CPF_SITE_TEMP"', workflow)
        self.assertNotIn("upload-artifact", workflow)
        for text in (workflow, (workflows / "ci.yml").read_text()):
            self.assertIn("actions/setup-go@v5", text)
            self.assertIn("go install filippo.io/age/cmd/...@v1.3.0", text)

    def test_hybrid_recipient_is_one_committed_line(self):
        recipient = (ROOT / "tests" / "fixtures" / "site-fixtures.recipient").read_text()
        self.assertEqual(len(recipient.splitlines()), 1)
        self.assertTrue(recipient.startswith("age1pq1"))
        self.assertTrue(recipient.endswith("\n"))
        self.assertNotIn("AGE-SECRET-KEY", recipient)


class PublicReplayTests(unittest.TestCase):
    def contest_list_files(self):
        public = ROOT / "tests" / "fixtures" / "sites" / "codeforces" / "contest-list"
        return {f"codeforces/contest-list/{entry.name}": entry.read_bytes()
                for entry in public.iterdir()}

    def test_contest_list_schema_rejects_bad_options_and_expectations(self):
        files = self.contest_list_files()
        record = fixtures.parse_toml(files["codeforces/contest-list/case.toml"])
        changes = [
            {"now": None}, {"now": "2026-02-30T00:00:00Z"},
            {"now": "2026-12-28T00:00:00+00:00"}, {"now": 42},
            {"input": "atcoder"}, {"adapter": "cses"},
            {"gym": "false"}, {"archive": False},
            {"expect": {"unexpected": 1}}, {"expect": {"count": True}},
            {"expect": {"fetchable": -1}}, {"expect": {"phases": {"unknown": 0}}},
            {"expect": {"phases": {"ended": True}}}, {"expect": {"entries": {}}},
            {"expect": {"entries": [{}]}},
            {"expect": {"entries": [{"identity": "codeforces:9101", "unknown": 1}]}},
            {"expect": {"entries": [{"identity": "codeforces:9101", "phase": "BEFORE"}]}},
            {"expect": {"entries": [{"identity": "codeforces:9101", "start": "bad"}]}},
            {"expect": {"entries": [{"identity": "codeforces:9101", "duration_seconds": True}]}},
            {"expect": {"entries": [{"identity": "codeforces:9101", "fetchable": 1}]}},
            {"expect": {"error": "parser_failure", "count": 0}},
            {"expect": {"error": "parser_failure", "failure": "parser_failure"}},
        ]
        fixtures.validate_contest_list(record)
        for change in changes:
            with self.subTest(change=change), self.assertRaises(fixtures.FixtureError):
                fixtures.validate_contest_list({**copy.deepcopy(record), **change})
        for key in ("failure", "error"):
            fixtures.validate_contest_list({**record, "expect": {key: "parser_failure",
                                                                 "reason": "metadata"}})
        # A partial expectation checks only the requested phases and entry fields.
        fixtures.validate_contest_list({**record, "expect": {"phases": {"ended": 1},
                                      "entries": [{"identity": "codeforces:9105"}]}})

    def test_contest_list_body_paths_and_selection_are_checked(self):
        files = self.contest_list_files()
        name = "codeforces/contest-list/case.toml"
        fixtures.validate_cases(files)
        for body in ("../body-0.json", "/body-0.json", "a//b.json", "./body-0.json",
                     "a\\b.json", "bad name.json", "a" * 101, "missing.json"):
            changed = files[name].replace(b'body-0.json', body.encode())
            with self.subTest(body=body), self.assertRaises(fixtures.FixtureError):
                data = corpus({**files, name: changed})
                fixtures.validate(data, lock_for(data))
        nested = files[name].replace(b'body-0.json', b'bodies/body-0.json')
        fixtures.validate_cases({name: nested,
                                "codeforces/contest-list/bodies/body-0.json":
                                files["codeforces/contest-list/body-0.json"]})
        with self.assertRaisesRegex(fixtures.FixtureError, "selection"):
            fixtures.validate_cases({**files, name: files[name].replace(
                b'selection = "contest_list"', b'selection = "unknown"')})

    def test_short_rate_limits_record_both_retries(self):
        for name, prefix in (("description-429", 0), ("samples-429", 1)):
            with self.subTest(case=name):
                directory = ROOT / "tests" / "fixtures" / "sites" / "aoj" / name
                record = fixtures.parse_toml((directory / "case.toml").read_bytes())
                self.assertEqual(record["expect"]["failure"], "rate_limited")
                exchanges = record["exchange"]
                self.assertEqual(len(exchanges), prefix + 3)
                attempts = exchanges[prefix:]
                for attempt in attempts:
                    self.assertEqual(attempt, attempts[0])
                    self.assertEqual(attempt["status"], 429)
                    self.assertEqual(attempt["headers"], [["Retry-After", "1"]])
                    self.assertTrue((directory / attempt["body"]).is_file())


if __name__ == "__main__":
    unittest.main()
