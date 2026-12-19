"""Offline Baekjoon fixture reproducibility and canonical-byte checks."""
from html.parser import HTMLParser
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import boj_fixtures as fixtures

REPO = Path(__file__).resolve().parent.parent


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.values = {}
        self.current = None

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "pre":
            self.current = attrs.get("id")
            if self.current:
                self.values[self.current] = ""
        if tag == "br" and self.current:
            self.values[self.current] += "\n"

    def handle_endtag(self, tag):
        if tag == "pre":
            self.current = None

    def handle_data(self, data):
        if self.current:
            self.values[self.current] += data


class BojFixtures(unittest.TestCase):
    def test_rebuild_preserves_all_bytes(self):
        with tempfile.TemporaryDirectory(prefix=".boj-fixtures-", dir=REPO) as temporary:
            root = Path(temporary)
            with patch.object(fixtures, "ROOT", root):
                fixtures.main()
            actual = {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}
        expected = {p.relative_to(fixtures.ROOT): p.read_bytes() for p in fixtures.ROOT.rglob("*") if p.is_file()}
        self.assertEqual(actual, expected)
        self.assertIn(b"\r\n", expected[Path("canonical-bytes") / "body-0.html"])

    def test_requests_and_expected_samples(self):
        cases = sorted(fixtures.ROOT.glob("*/case.toml"))
        self.assertGreaterEqual(len(cases), 40)
        for path in cases:
            with self.subTest(case=path.parent.name):
                record = tomllib.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(record["adapter"], "boj")
                self.assertEqual(record["selection"], "problem")
                exchanges = record.get("exchange", [])
                if path.parent.name.startswith("unsupported-"):
                    self.assertEqual(exchanges, [])
                    self.assertEqual(record["expect"]["failure"], "unsupported")
                    continue
                self.assertEqual(len(exchanges), 1)
                exchange = exchanges[0]
                self.assertEqual(exchange["url"], fixtures.URL)
                self.assertEqual(exchange.get("method", "GET"), "GET")
                expect = record["expect"]
                if "failure" in expect:
                    continue
                self.assertEqual(expect["identity"], "boj:1000")
                pairs = [(s["input"], s["answer"]) for s in expect["samples"]]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertLessEqual(len(pairs), 64)
                if expect["kind"] == "interactive":
                    self.assertEqual(pairs, [])
                    self.assertIn("interactive_samples_skipped", expect["warnings"])
                    continue
                parser = Samples()
                # HTML input-stream normalization precedes character references.
                body = (path.parent / exchange["body"]).read_bytes().decode("utf-8")
                parser.feed(body.replace("\r\n", "\n").replace("\r", "\n"))
                for i, pair in enumerate(pairs, 1):
                    for side, expected in zip(("input", "output"), pair):
                        text = parser.values[f"sample-{side}-{i}"].replace("\r\n", "\n").replace("\r", "\n").replace("\u00a0", " ")
                        if text and not text.endswith("\n"):
                            text += "\n"
                        self.assertEqual(text, expected)


if __name__ == "__main__":
    unittest.main()
