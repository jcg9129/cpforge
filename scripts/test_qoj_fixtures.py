"""Validate QOJ replay records and ZIP bytes independently of the Rust reader."""
import hashlib
import io
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
import zipfile

import qoj_fixtures as fixtures


class QojFixtures(unittest.TestCase):
    def records(self):
        for path in sorted(fixtures.ROOT.glob("*/case.toml")):
            yield path.parent, tomllib.loads(path.read_text(encoding="utf-8"))

    def test_records_and_request_allowlist(self):
        count = 0
        for directory, record in self.records():
            self.assertEqual(record["adapter"], "qoj")
            exchanges = record.get("exchange", [])
            self.assertLessEqual(len(exchanges), 3)
            if exchanges:
                self.assertEqual(exchanges[0]["url"], fixtures.URL)
            for exchange in exchanges:
                self.assertIn(exchange["url"], (fixtures.URL, fixtures.DOWNLOAD, fixtures.CACHED))
                self.assertTrue((directory / exchange["body"]).is_file())
                self.assertEqual(exchange["body_encoding"], "identity")
            if "failure" not in record["expect"]:
                pairs = [tuple((p[side] if side in p else (p[side + "_len"], p[side + "_sha256"]))
                               for side in ("input", "answer")) for p in record["expect"]["samples"]]
                self.assertEqual(len(pairs), len(set(pairs)))
            count += 1
        self.assertGreaterEqual(count, 70)

    def test_successful_zip_bytes_with_standard_library(self):
        count = 0
        for directory, record in self.records():
            if "failure" in record["expect"] or len(record.get("exchange", [])) != 3:
                continue
            with zipfile.ZipFile(io.BytesIO((directory / "body-2.bin").read_bytes())) as archive:
                pairs = []
                for info in archive.infolist():
                    _, _, basename = info.filename.rpartition("/")
                    match = re.fullmatch(r"(.*?)([0-9]{1,4})\.in", basename)
                    if not match:
                        continue
                    prefix = info.filename[:-3]
                    partners = [name for name in archive.namelist()
                                if name in (prefix + ".ans", prefix + ".out")]
                    self.assertEqual(len(partners), 1)
                    pairs.append((int(match[2]), archive.read(info), archive.read(partners[0])))
                pairs.sort()
                expected = record["expect"]["samples"]
                self.assertEqual(len(pairs), len(expected))
                for (_, a, b), pair in zip(pairs, expected):
                    for side, value in (("input", a), ("answer", b)):
                        if side in pair:
                            self.assertEqual(value, pair[side].encode())
                        else:
                            self.assertEqual(len(value), pair[side + "_len"])
                            self.assertEqual(hashlib.sha256(value).hexdigest(), pair[side + "_sha256"])
            count += 1
        self.assertGreaterEqual(count, 12)

    def test_interactive_badge_records_skip_all_attachment_exchanges(self):
        for name in ("interactive-badge", "interactive-no-attachments", "interactive-collapsed",
                     "interactive-unparsed-limits"):
            with self.subTest(case=name):
                directory = fixtures.ROOT / name
                record = tomllib.loads((directory / "case.toml").read_text(encoding="utf-8"))
                expected = record["expect"]
                self.assertEqual(expected["kind"], "interactive")
                self.assertEqual(expected["samples"], [])
                warnings = (["limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"]
                            if name == "interactive-unparsed-limits" else [])
                self.assertEqual(expected["warnings"], warnings + ["interactive_samples_skipped"])
                self.assertEqual(expected["title"], "Archive Sum")
                self.assertEqual(expected["limits"], {} if warnings else {
                    "time_ms": 1000, "memory_bytes": 268435456})
                self.assertEqual([e["url"] for e in record["exchange"]], [fixtures.URL])
                self.assertEqual({p.name for p in directory.iterdir()}, {"case.toml", "body-0.bin"})
                page = (directory / "body-0.bin").read_text(encoding="utf-8")
                self.assertEqual('>Attachments</a>' in page, name != "interactive-no-attachments")

    def test_badge_near_misses_keep_batch_archive_requests(self):
        for name in ("green-other-label", "lowercase-interactive", "interactive-other-text",
                     "interactive-outside-content", "interactive-not-badge"):
            with self.subTest(case=name):
                record = tomllib.loads((fixtures.ROOT / name / "case.toml").read_text(encoding="utf-8"))
                self.assertEqual(record["expect"]["kind"], "batch")
                self.assertEqual(record["expect"]["warnings"], [])
                self.assertEqual(record["expect"]["samples"], [{"input": "1 2\r\n", "answer": "3"}])
                self.assertEqual([e["url"] for e in record["exchange"]],
                                 [fixtures.URL, fixtures.DOWNLOAD, fixtures.CACHED])

    def test_badge_does_not_override_invalid_submission_placeholders(self):
        for name in ("interactive-multi-file", "interactive-no-answer"):
            with self.subTest(case=name):
                record = tomllib.loads((fixtures.ROOT / name / "case.toml").read_text(encoding="utf-8"))
                self.assertEqual(record["expect"], {"failure": "unsupported", "reason": "kind"})
                self.assertEqual([e["url"] for e in record["exchange"]], [fixtures.URL])

    def test_bad_crc_and_unselected_payload_vectors_are_effective(self):
        def archive(name):
            return zipfile.ZipFile(io.BytesIO((fixtures.ROOT / name / "body-2.bin").read_bytes()))
        with archive("crc-mismatch") as reader:
            with self.assertRaises(zipfile.BadZipFile):
                reader.read("ex_1.in")
        with archive("unselected-never-inflated") as reader:
            self.assertGreater(reader.getinfo("statement.pdf").file_size, 64 * 1024 * 1024)
            self.assertEqual(reader.read("ex_1.in"), b"1 2\r\n")
        with archive("oversize-entry") as reader:
            self.assertEqual(reader.getinfo("ex_1.in").file_size, 8 * 1024 * 1024 + 1)

    def test_checked_in_corpus_is_reproducible(self):
        original = fixtures.ROOT
        digest = lambda path: hashlib.sha256(path.read_bytes()).digest()
        expected = {p.relative_to(original): digest(p) for p in original.rglob("*") if p.is_file()}
        with tempfile.TemporaryDirectory(prefix="cpf-qoj-fixtures-") as temporary:
            try:
                fixtures.ROOT = Path(temporary)
                fixtures.main()
                actual = {p.relative_to(fixtures.ROOT): digest(p)
                          for p in fixtures.ROOT.rglob("*") if p.is_file()}
            finally:
                fixtures.ROOT = original
        self.assertEqual(actual, expected)


if __name__ == "__main__":
    unittest.main()
