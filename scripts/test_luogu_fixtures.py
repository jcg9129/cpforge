"""Offline checks for Luogu fixture records and exact embedded JSON bytes."""
import json
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import luogu_fixtures as fixtures

REPO = Path(__file__).resolve().parent.parent


class LuoguFixtures(unittest.TestCase):
    def test_rebuild_preserves_every_fixture_and_cr_byte(self):
        with tempfile.TemporaryDirectory(prefix=".luogu-fixtures-", dir=REPO) as temporary:
            root = Path(temporary)
            with patch.object(fixtures, "ROOT", root):
                fixtures.main()
            actual = {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}
        expected = {p.relative_to(fixtures.ROOT): p.read_bytes()
                    for p in fixtures.ROOT.rglob("*") if p.is_file()}
        self.assertEqual(actual.keys(), expected.keys())
        for name in actual:
            self.assertEqual(actual[name], expected[name], str(name))
        self.assertIn(b"\r\n", expected[Path("final-lf") / "body-0.html"])

    def test_records_use_one_canonical_request_or_refuse_without_requests(self):
        cases = sorted(fixtures.ROOT.glob("*/case.toml"))
        self.assertGreaterEqual(len(cases), 85)
        for path in cases:
            with self.subTest(case=path.parent.name):
                record = tomllib.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(record["adapter"], "luogu")
                self.assertEqual(record["selection"], "problem")
                exchanges = record.get("exchange", [])
                if path.parent.name.startswith("unsupported-"):
                    self.assertEqual(exchanges, [])
                    self.assertEqual(record["expect"]["failure"], "unsupported")
                    continue
                self.assertEqual(len(exchanges), 1)
                exchange = exchanges[0]
                self.assertRegex(exchange["url"], r"^https://www\.luogu\.com\.cn/problem/[A-Z][A-Za-z0-9_]{1,31}$")
                self.assertEqual(exchange.get("method", "GET"), "GET")
                self.assertFalse(exchange["conditional"])
                self.assertNotIn("request_body", exchange)
                body = (path.parent / exchange["body"]).read_text(encoding="utf-8")
                expect = record["expect"]
                if "failure" in expect:
                    continue
                contexts = re.findall(r'<script id="lentille-context" type="application/json">(.*?)</script>', body, re.S)
                self.assertEqual(len(contexts), 1)
                context = json.loads(contexts[0])
                self.assertEqual(context["template"], "problem.show")
                problem = context["data"]["problem"]
                self.assertEqual(expect["identity"], "luogu:" + problem["pid"])
                self.assertEqual(expect["url"], exchange["url"])
                self.assertEqual(expect["kind"], "batch")
                pairs = [(p["input"], p["answer"]) for p in expect["samples"]]
                self.assertLessEqual(len(pairs), 64)
                self.assertEqual(len(pairs), len(set(pairs)))
                actual = [[s + "\n" if s and not s.endswith("\n") else s for s in pair]
                          for pair in problem["samples"]]
                self.assertEqual(actual, [list(pair) for pair in pairs])
                for field, scale, output in [("time", 1, "time_ms"), ("memory", 1024, "memory_bytes")]:
                    values = problem.get("limits", {}).get(field)
                    valid = (isinstance(values, list) and bool(values)
                             and all(type(v) is int and 0 < v * scale <= 2**53 for v in values))
                    if valid:
                        self.assertEqual(expect["limits"][output], max(values) * scale)
                    else:
                        self.assertNotIn(output, expect["limits"])
                        self.assertIn(f"limits_unparsed{{{output}}}", expect["warnings"])
                    self.assertEqual(expect["availability"][output], bool(valid))

    def test_http_and_template_failure_records_follow_shared_status_rules(self):
        for path in sorted(fixtures.ROOT.glob("*/case.toml")):
            record = tomllib.loads(path.read_text(encoding="utf-8"))
            for exchange in record.get("exchange", []):
                with self.subTest(case=path.parent.name):
                    status = exchange["status"]
                    headers = {key.lower(): value for key, value in exchange["headers"]}
                    expected = record["expect"].get("failure")
                    if status == 403 or headers.get("cf-mitigated") == "challenge":
                        self.assertEqual(expected, "challenge")
                    elif status in (401, 404, 429):
                        self.assertEqual(expected, {401: "auth_required", 404: "not_found", 429: "rate_limited"}[status])
                    elif status == 302:
                        self.assertEqual(expected, "auth_required" if headers["location"] == "/auth/login" else "unrecognized")
                    elif path.parent.name.startswith("error-template-"):
                        self.assertEqual(expected, "not_found" if path.parent.name.endswith("404") else "unrecognized")
                        self.assertEqual(record["expect"]["reason"], "" if expected == "not_found" else "markers")

    def test_raw_sample_strings_keep_cr_unicode_entities_and_leading_lf(self):
        record = tomllib.loads((fixtures.ROOT / "final-lf" / "case.toml").read_text(encoding="utf-8"))
        pairs = record["expect"]["samples"]
        self.assertEqual(pairs[0], {"input": "", "answer": ""})
        self.assertEqual(pairs[1], {"input": "a\rb\r\n", "answer": "c\r\n"})
        self.assertEqual(pairs[2], {"input": "汉字\u00a0&amp;<br>\n", "answer": "<tag>\n\n"})
        self.assertEqual(pairs[3], {"input": "\nleading\n\n", "answer": "tail\n"})


if __name__ == "__main__":
    unittest.main()
