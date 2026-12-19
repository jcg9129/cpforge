"""Offline checks of UOJ request records, exact sample bytes and reproducibility."""
import hashlib
import io
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
import zipfile

import uoj_fixtures as fixtures


class UojFixtures(unittest.TestCase):
    def records(self):
        for path in sorted(fixtures.ROOT.glob("*/case.toml")):
            yield path.parent, tomllib.loads(path.read_text(encoding="utf-8"))

    def test_request_allowlist_and_distinct_pairs(self):
        seen = set()
        count = 0
        for directory, record in self.records():
            self.assertEqual(record["adapter"], "uoj")
            exchanges = record.get("exchange", [])
            self.assertLessEqual(len(exchanges), 3)
            if directory.name.startswith("unsupported-"):
                self.assertEqual(exchanges, [])
            if exchanges:
                self.assertEqual(exchanges[0]["url"], fixtures.URL)
            for exchange in exchanges:
                self.assertIn(exchange["url"], (fixtures.URL, fixtures.DOWNLOAD, fixtures.CACHED))
                self.assertTrue((directory / exchange["body"]).is_file())
                self.assertEqual(exchange["body_encoding"], "identity")
            for pair in record["expect"].get("samples", []):
                key = (pair["input"], pair["answer"])
                self.assertNotIn(key, seen, directory.name)
                seen.add(key)
            count += 1
        self.assertGreaterEqual(count, 60)

    def test_successful_archives_with_standard_library(self):
        methods = set()
        for directory, record in self.records():
            if "failure" in record["expect"] or len(record.get("exchange", [])) < 2:
                continue
            body = record["exchange"][-1]["body"]
            with zipfile.ZipFile(io.BytesIO((directory / body).read_bytes())) as archive:
                pairs = []
                for info in archive.infolist():
                    basename = info.filename.rpartition("/")[2]
                    match = re.fullmatch(r"(.*?)([0-9]{1,4})\.in", basename)
                    if match:
                        prefix = info.filename[:-3]
                        partners = [name for name in archive.namelist()
                                    if name in (prefix + ".ans", prefix + ".out")]
                        self.assertEqual(len(partners), 1)
                        methods.add(info.compress_type)
                        pairs.append((int(match[2]), archive.read(info), archive.read(partners[0])))
                pairs.sort()
                self.assertEqual([(a, b) for _, a, b in pairs],
                                 [(p["input"].encode(), p["answer"].encode())
                                  for p in record["expect"]["samples"]])
        self.assertEqual(methods, {zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED})

    def test_direct_and_redirect_requests_and_pdf(self):
        records = {directory.name: record for directory, record in self.records()}
        self.assertEqual([e["status"] for e in records["ordinary"]["exchange"]], [200, 200])
        self.assertEqual([e["status"] for e in records["redirect"]["exchange"]], [200, 302, 200])
        for name in ("pdf", "pdf-empty-article"):
            self.assertNotIn("time_ms", records[name]["expect"]["limits"])
            self.assertNotIn("memory_bytes", records[name]["expect"]["limits"])
            self.assertEqual(len(records[name]["exchange"]), 2)
        self.assertEqual(records["no-samples-link"]["expect"]["warnings"], ["no_samples"])
        self.assertEqual(len(records["no-samples-link"]["exchange"]), 1)

    def test_checked_in_corpus_is_reproducible(self):
        original = fixtures.ROOT
        def digests(root):
            return {p.relative_to(root): hashlib.sha256(p.read_bytes()).digest()
                    for p in root.rglob("*") if p.is_file()}
        expected = digests(original)
        with tempfile.TemporaryDirectory(prefix="cpf-uoj-fixtures-") as temporary:
            try:
                fixtures.ROOT = Path(temporary)
                fixtures.main()
                actual = digests(fixtures.ROOT)
            finally:
                fixtures.ROOT = original
        self.assertEqual(actual, expected)


if __name__ == "__main__":
    unittest.main()
