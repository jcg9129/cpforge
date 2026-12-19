"""Offline checks for LibreOJ fixture records and reproducible byte bodies."""
import json
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import loj_fixtures as fixtures

REPO = Path(__file__).resolve().parent.parent


class LojFixtures(unittest.TestCase):
    def test_rebuild_preserves_every_file_and_cr_byte(self):
        with tempfile.TemporaryDirectory(prefix=".loj-fixtures-", dir=REPO) as temporary:
            root = Path(temporary)
            with patch.object(fixtures, "ROOT", root):
                fixtures.main()
            actual = {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}
        expected = {p.relative_to(fixtures.ROOT): p.read_bytes()
                    for p in fixtures.ROOT.rglob("*") if p.is_file()}
        self.assertEqual(actual.keys(), expected.keys())
        for name in actual:
            self.assertEqual(actual[name], expected[name], str(name))
        self.assertIn(b"\r\n", expected[Path("final-lf") / "body-0.json"])

    def test_post_exchange_and_sample_records_satisfy_the_contract(self):
        order = ["displayId", "localizedContentsOfLocale", "tagsOfLocale", "samples", "judgeInfo",
                 "judgeInfoToBePreprocessed", "statistics", "discussionCount", "permissionOfCurrentUser",
                 "lastSubmissionAndLastAcceptedSubmission"]
        for path in sorted(fixtures.ROOT.glob("*/case.toml")):
            with self.subTest(case=path.parent.name):
                record = tomllib.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(record["adapter"], "loj")
                self.assertEqual(record["selection"], "problem")
                exchanges = record.get("exchange", [])
                if path.parent.name.startswith("unsupported-"):
                    self.assertEqual(exchanges, [])
                    self.assertEqual(record["expect"]["failure"], "unsupported")
                    continue
                self.assertEqual(len(exchanges), 1)
                exchange = exchanges[0]
                self.assertEqual(exchange["method"], "POST")
                self.assertEqual(exchange["url"], "https://api.loj.ac/api/problem/getProblem")
                request = json.loads(exchange["request_body"])
                self.assertEqual(list(request), order)
                self.assertIs(type(request["displayId"]), int)
                self.assertEqual(request["displayId"], 1)
                for key in order[1:3]:
                    self.assertEqual(request[key], "en_US")
                for key in order[3:6]:
                    self.assertIs(request[key], True)
                for key in order[6:]:
                    self.assertIs(request[key], False)
                self.assertEqual(json.dumps(request, separators=(",", ":")), exchange["request_body"])
                self.assertFalse(exchange["conditional"])
                self.assertIn(exchange["status"], (201, 302, 403, 429))
                self.assertTrue((path.parent / exchange["body"]).is_file())
                if "failure" not in record["expect"]:
                    pairs = [(p["input"], p["answer"]) for p in record["expect"]["samples"]]
                    self.assertLessEqual(len(pairs), 64)
                    self.assertEqual(len(set(pairs)), len(pairs))
                    for pair in pairs:
                        for side in pair:
                            self.assertTrue(not side or side.endswith("\n"))

    def test_large_success_reaches_past_the_error_prefix_cap(self):
        for name in ("large-201", "gzip-201"):
            body = (fixtures.ROOT / name / "body-0.json").read_bytes()
            self.assertGreater(len(body), 64 * 1024)
            data = json.loads(body)
            self.assertEqual(data["samples"], [{"inputData": "1 2", "outputData": "3"}])


if __name__ == "__main__":
    unittest.main()
