"""Offline Quera fixture checks; no Rust compilation or live requests."""
import json
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import quera_fixtures as fixtures

REPO = Path(__file__).resolve().parents[1]


class QueraFixtures(unittest.TestCase):
    def test_rebuild_is_byte_exact(self):
        with tempfile.TemporaryDirectory(prefix=".quera-fixtures-", dir=REPO) as temporary:
            root = Path(temporary)
            with patch.object(fixtures, "ROOT", root):
                fixtures.main()
            actual = {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}
        expected = {p.relative_to(fixtures.ROOT): p.read_bytes()
                    for p in fixtures.ROOT.rglob("*") if p.is_file()}
        self.assertEqual(actual, expected)
        body = expected[Path("ordinary/body-0.html")].decode("utf-8")
        description = json.loads(re.search(r'<script[^>]*>(.*?)</script>', body, re.S)[1])["props"]["pageProps"]["problem"]["description"]
        self.assertIn("\r\n", description)

    def test_records_have_one_canonical_get_or_no_requests(self):
        cases = sorted(fixtures.ROOT.glob("*/case.toml"))
        self.assertGreaterEqual(len(cases), 70)
        for path in cases:
            with self.subTest(case=path.parent.name):
                record = tomllib.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(record["adapter"], "quera")
                self.assertEqual(record["selection"], "problem")
                if path.parent.name.startswith("unsupported-") or path.parent.name == "contest-path":
                    self.assertEqual(record.get("exchange", []), [])
                    self.assertEqual(record["expect"]["failure"], "unsupported")
                    continue
                self.assertEqual(len(record["exchange"]), 1)
                exchange = record["exchange"][0]
                self.assertRegex(exchange["url"], r"^https://quera\.org/problemset/[1-9][0-9]{0,8}$")
                self.assertEqual(exchange.get("method", "GET"), "GET")
                self.assertFalse(exchange["conditional"])
                self.assertNotIn("request_body", exchange)
                expect = record["expect"]
                if "failure" in expect:
                    continue
                body = (path.parent / exchange["body"]).read_text(encoding="utf-8")
                context = json.loads(re.search(r'<script[^>]*>(.*?)</script>', body, re.S)[1])
                problem = context["props"]["pageProps"]["problem"]
                self.assertEqual(expect["identity"], f'quera:{problem["pk"]}')
                self.assertEqual(expect["url"], exchange["url"])
                pairs = [(p["input"], p["answer"]) for p in expect["samples"]]
                self.assertLessEqual(len(pairs), 64)
                self.assertEqual(len(pairs), len(set(pairs)))
                for pair in pairs:
                    for sample in pair:
                        self.assertNotIn("\r", sample)
                        self.assertTrue(not sample or sample.endswith("\n"))

    def test_limit_expectations_and_exact_whitespace(self):
        for name in ["persian-digits", "arabic-indic-digits", "ascii-digits"]:
            record = tomllib.loads((fixtures.ROOT / name / "case.toml").read_text(encoding="utf-8"))
            self.assertEqual(record["expect"]["limits"], {"time_ms": 500, "memory_bytes": 256 * 2**20})
        record = tomllib.loads((fixtures.ROOT / "canonical-bytes/case.toml").read_text(encoding="utf-8"))
        self.assertEqual(record["expect"]["samples"][0]["input"], "\n leading  \n\t<&amp;>\n\n")
        self.assertEqual(record["expect"]["samples"][1]["input"], "## ورودی نمونه\n")

    def test_registry_transport_and_smoke_integration(self):
        import docs_sites
        import live_smoke
        self.assertIn('| `quera` | `https://quera.org/problemset/368743`', docs_sites.table())
        problem = next(p for p in live_smoke.PROBLEMS if p.adapter == "quera")
        self.assertEqual(problem.wire_hosts, ("quera.org",))
        self.assertEqual(problem.max_requests, 1)
        for week in [1, 2, 3]:
            self.assertLessEqual(sum(p.max_requests for p in live_smoke.select_problems(week=week)), 24)


if __name__ == "__main__":
    unittest.main()
