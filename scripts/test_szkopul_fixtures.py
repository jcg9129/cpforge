"""Offline Szkopuł fixture integrity, request identity and sample-byte checks."""
from html import unescape
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import szkopul_fixtures as fixtures

REPO = Path(__file__).resolve().parent.parent


class SzkopulFixtures(unittest.TestCase):
    def test_rebuild_preserves_every_file_and_cr(self):
        with tempfile.TemporaryDirectory(prefix=".szkopul-fixtures-", dir=REPO) as temporary:
            root = Path(temporary)
            with patch.object(fixtures, "ROOT", root):
                fixtures.main()
            actual = {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}
        expected = {p.relative_to(fixtures.ROOT): p.read_bytes()
                    for p in fixtures.ROOT.rglob("*") if p.is_file()}
        self.assertEqual(actual, expected)
        self.assertIn(b"\r\n", expected[Path("canonical-bytes") / "body-0.html"])

    def test_records_preserve_canonical_urls_and_fixed_language_order(self):
        cases = sorted(fixtures.ROOT.glob("*/case.toml"))
        self.assertGreaterEqual(len(cases), 50)
        for path in cases:
            with self.subTest(case=path.parent.name):
                record = tomllib.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(record["adapter"], "szkopul")
                self.assertEqual(record["selection"], "problem")
                exchanges = record.get("exchange", [])
                expect = record["expect"]
                if expect.get("failure") == "unsupported":
                    self.assertEqual(exchanges, [])
                    continue
                self.assertIn(len(exchanges), (1, 2))
                for i, exchange in enumerate(exchanges):
                    self.assertRegex(exchange["url"], r"^https://szkopul\.edu\.pl/problemset/problem/[A-Za-z0-9_-]{1,32}/site/\?key=statement$")
                    self.assertEqual(exchange.get("method", "GET"), "GET")
                    self.assertNotIn("request_body", exchange)
                    self.assertEqual(exchange["request_language"], ["pl", "en"][i])
                    self.assertFalse(exchange["conditional"])
                    if len(exchanges) == 2 and i == 0:
                        body = (path.parent / exchange["body"]).read_bytes()
                        self.assertIn(b'application/pdf', body)
                        self.assertNotIn(b'width="100%"', body)
                if "failure" in expect:
                    continue
                self.assertEqual(expect["url"], exchanges[0]["url"])
                key = expect["identity"].split(":")[1]
                self.assertEqual(expect["url"], fixtures.url(key))
                self.assertEqual(expect["kind"], "batch")
                self.assertFalse(expect["availability"]["time_ms"])
                self.assertNotIn("time_ms", expect["limits"])
                self.assertFalse(any("time_ms" in w for w in expect["warnings"]))
                pairs = [(s["input"], s["answer"]) for s in expect["samples"]]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertLessEqual(len(pairs), 64)
                self.assertEqual("no_samples" in expect["warnings"], not pairs)
                english = "statement_language{en}" in expect["warnings"]
                body = (path.parent / exchanges[int(english)]["body"]).read_bytes().decode("utf-8")
                if pairs:
                    # Independently check the pre bodies against §7, including
                    # HTML5's newline immediately after the pre start tag.
                    pres = re.findall(r"<pre>(.*?)</pre>", body, re.S)
                    actual = []
                    for pre in pres:
                        pre = pre.replace("\r\n", "\n").replace("\r", "\n")
                        pre = pre.removeprefix("\n")
                        pre = re.sub(r"<br\s*/?>", "\n", pre)
                        pre = unescape(pre).replace("\r\n", "\n").replace("\r", "\n").replace("\u00a0", " ")
                        actual.append(pre + "\n" if pre and not pre.endswith("\n") else pre)
                    self.assertEqual(actual, [side for pair in pairs for side in pair])
                if "statement_pdf" in expect["warnings"]:
                    self.assertEqual(len(exchanges), 2)
                    self.assertNotIn("memory_bytes", expect["limits"])
                    self.assertEqual(expect["warnings"], ["statement_pdf", "no_samples"])

    def test_label_variants_have_distinct_pairs_and_language_fallback_keeps_spaces(self):
        def record(name):
            return tomllib.loads((fixtures.ROOT / name / "case.toml").read_text(encoding="utf-8"))["expect"]
        self.assertEqual(len(record("label-variants")["samples"]), 7)
        self.assertEqual(record("ordinary")["samples"][0]["input"], "7 13 \n")
        self.assertEqual(record("english-fallback")["samples"][0]["input"], "9 18\n")
        for name in ("missing-input-pre", "missing-answer-pre", "answer-first", "two-inputs", "dangling-input", "valid-then-broken"):
            self.assertEqual(record(name)["samples"], [])
            self.assertEqual(record(name)["warnings"], ["samples_unparsed", "no_samples"])


if __name__ == "__main__":
    unittest.main()
