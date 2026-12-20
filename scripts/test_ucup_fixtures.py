"""Validate the Universal Cup replay corpus independently of the Rust adapter."""
import hashlib
import io
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
import zipfile

import ucup_fixtures as fixtures


class UcupFixtures(unittest.TestCase):
    def records(self):
        for path in sorted(fixtures.ROOT.glob("*/case.toml")):
            yield path.parent, tomllib.loads(path.read_text(encoding="utf-8"))

    def test_records_requests_and_distinct_samples(self):
        count = 0
        for directory, record in self.records():
            self.assertEqual(record["adapter"], "ucup")
            exchanges = record.get("exchange", [])
            if directory.name.startswith("unsupported-"):
                self.assertEqual(exchanges, [])
            if exchanges:
                self.assertEqual(exchanges[0]["url"], record["input"])
            for item in exchanges:
                self.assertIn(item["url"], (fixtures.URL, fixtures.CONTEST, fixtures.DOWNLOAD, fixtures.CACHED))
                self.assertTrue((directory / item["body"]).is_file())
                self.assertEqual(item["body_encoding"], "identity")
            pairs = [(p["input"], p["answer"]) for p in record["expect"].get("samples", [])]
            self.assertEqual(len(pairs), len(set(pairs)))
            count += 1
        self.assertGreaterEqual(count, 91)

    def test_direct_and_redirect_mixed_archives_preserve_raw_bytes(self):
        for name, index in [("ordinary", 1), ("redirect", 2)]:
            data = (fixtures.ROOT / name / f"body-{index}.bin").read_bytes()
            with zipfile.ZipFile(io.BytesIO(data)) as archive:
                self.assertEqual([info.compress_type for info in archive.infolist()], [0, 8, 8, 0])
                for number, pair in enumerate(fixtures.PAIRS, 1):
                    for ext, expected in zip(("in", "ans"), pair):
                        self.assertEqual(archive.read(f"ex_{number}.{ext}"), expected.encode())

    def test_contest_rows_and_bound(self):
        records = {directory.name: record for directory, record in self.records()}
        for name, size in [("contest", 14), ("contest-empty", 0), ("contest-51", 51)]:
            members = records[name]["expect"]["members"]
            self.assertEqual(len(members), size)
            self.assertEqual(len(records[name]["exchange"]), 1)
            self.assertEqual(len({identity for _, identity in members}), size)

    def test_real_problem_header_and_three_table_dashboard(self):
        page = (fixtures.ROOT / "ordinary/body-0.bin").read_text(encoding="utf-8")
        self.assertNotIn('<h1 class="page-header"', page)
        self.assertIn('<div class="page-header row">', page)
        headings = re.findall(r'<h1[^>]*>(.*?)</h1>', page, re.DOTALL)
        self.assertEqual(len(headings), 4)  # Two banner headings, stage, problem.
        self.assertEqual(headings[-1].strip(), "B. Acrobats")
        dashboard = (fixtures.ROOT / "contest/body-0.bin").read_text(encoding="utf-8")
        tables = re.findall(r'<table\b[^>]*>(.*?)</table>', dashboard, re.DOTALL)
        self.assertEqual([re.findall(r'<th>(.*?)</th>', table) for table in tables],
                         [["#", "Problem"], ["Title", "Content", "Time"],
                          ["Asker", "When", "Questions"]])

    def test_problem_title_prefix_expectations(self):
        records = {directory.name: record for directory, record in self.records()}
        for name, title in [
            ("ordinary", "Acrobats"),
            ("matching-title-prefix", "Acrobats"),
            ("title-from-header", "Acrobats"),
            ("unprefixed-title", "Acrobats"),
            ("collapsed-title", "Acrobats"),
            ("numeric-title-prefix", "#28900. Acrobats"),
            ("invalid-title-prefix", "b. Acrobats"),
            ("multi-letter-title-prefix", "AB. Acrobats"),
            ("long-title-prefix", "A1234. Acrobats"),
            ("missing-space-title", "B.Acrobats"),
            ("empty-title-prefix", ". Acrobats"),
            ("empty-prefix-name", "B."),
            ("empty-title", None),
            ("long-title", None),
        ]:
            with self.subTest(case=name):
                expected = records[name]["expect"]
                self.assertEqual(expected.get("title"), title)
                self.assertEqual(expected["availability"]["title"], title is not None)
                self.assertEqual(expected["warnings"], [] if title is not None else ["title_unparsed"])
                self.assertEqual(len(records[name]["exchange"]), 2)

    def test_header_rejections_and_dashboard_table_selection(self):
        records = {directory.name: record for directory, record in self.records()}
        for name in [
            "missing-page-header", "missing-centered-title", "centered-title-outside-header",
            "duplicate-centered-title", "duplicate-page-header", "old-page-header",
            "contest-missing-table", "contest-duplicate-table", "contest-wrong-headers",
            "contest-reversed-headers", "contest-extra-header", "contest-missing-thead",
        ]:
            with self.subTest(case=name):
                self.assertEqual(records[name]["expect"], dict(failure="unrecognized", reason="markers"))
                self.assertEqual(len(records[name]["exchange"]), 1)
        for name in ["contest-other-tables", "contest-collapsed-headers"]:
            with self.subTest(case=name):
                self.assertEqual(records[name]["expect"], records["contest"]["expect"])
                self.assertEqual(len(records[name]["exchange"]), 1)

    def test_checked_in_corpus_is_reproducible(self):
        original = fixtures.ROOT
        def digest(path):
            data = path.read_bytes()
            # zlib builds differ between platforms (Windows Python ships its
            # own), so a deflated entry's bytes are not portable. Compare an
            # intact archive by entry name, method and inflated content; any
            # other file (including deliberately broken archives) by bytes.
            if data.startswith(b"PK\x03\x04"):
                try:
                    with zipfile.ZipFile(io.BytesIO(data)) as archive:
                        return tuple((info.filename, info.compress_type, archive.read(info))
                                     for info in archive.infolist())
                except (zipfile.BadZipFile, OSError, ValueError, KeyError, EOFError):
                    pass
            return hashlib.sha256(data).digest()
        def digest_tree(root):
            return {p.relative_to(root): digest(p) for p in root.rglob("*") if p.is_file()}
        expected = digest_tree(original)
        with tempfile.TemporaryDirectory(prefix="cpf-ucup-fixtures-") as temporary:
            try:
                fixtures.ROOT = Path(temporary)
                fixtures.main()
                actual = digest_tree(fixtures.ROOT)
            finally:
                fixtures.ROOT = original
        self.assertEqual(actual, expected)


if __name__ == "__main__":
    unittest.main()
