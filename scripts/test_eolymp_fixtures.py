"""Offline reproducibility, request ordering and exact raw-byte assertions."""
import json
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import eolymp_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parent.parent


class EolympFixtures(unittest.TestCase):
    def test_rebuild_preserves_all_bytes(self):
        with tempfile.TemporaryDirectory(prefix=".eolymp-fixtures-", dir=REPO) as temporary:
            root = Path(temporary)
            with patch.object(fixtures, "ROOT", root):
                fixtures.main()
            actual = {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}
        expected = {p.relative_to(fixtures.ROOT): p.read_bytes() for p in fixtures.ROOT.rglob("*") if p.is_file()}
        self.assertEqual(actual, expected)
        self.assertEqual(expected[Path("ordinary/body-1.bin")], b"17 24\r\n")
        self.assertEqual(expected[Path("ordinary/body-2.bin")], b"41")

    def test_records_order_count_and_expected_bytes(self):
        cases = sorted(fixtures.ROOT.glob("*/case.toml"))
        self.assertGreaterEqual(len(cases), 65)
        for path in cases:
            with self.subTest(case=path.parent.name):
                doc = tomllib.loads(path.read_text(encoding="utf-8"))
                self.assertEqual(doc["adapter"], "eolymp")
                self.assertEqual(doc["selection"], "problem")
                exchanges = doc.get("exchange", [])
                expected = doc["expect"]
                if path.parent.name.startswith("unsupported-"):
                    self.assertEqual(exchanges, [])
                    self.assertEqual(expected["failure"], "unsupported")
                    continue
                self.assertRegex(exchanges[0]["url"], r"^https://eolymp\.com/problems/[1-9][0-9]{0,6}$")
                for exchange in exchanges:
                    self.assertEqual(exchange.get("method", "GET"), "GET")
                    self.assertTrue((path.parent / exchange["body"]).is_file())
                if "failure" in expected:
                    continue
                pairs = expected["samples"]
                self.assertEqual(len(exchanges), 1 + 2 * len(pairs))
                self.assertEqual(len(pairs), len({(p["input"], p["answer"]) for p in pairs}))
                page = (path.parent / exchanges[0]["body"]).read_text(encoding="utf-8")
                arguments = re.findall(r"<script>self\.__next_f\.push\((.*?)\)</script>", page)
                decoded = [json.loads(a) for a in arguments]
                flight = "".join(a[1] for a in decoded if a[0] == 1)
                # Our synthetic flight is a sequence of labelled JSON records.
                decoder = json.JSONDecoder()
                position = 0
                nodes = []
                for index in range(3):
                    prefix = f"{index}:"
                    self.assertTrue(flight[position:].startswith(prefix))
                    node, consumed = decoder.raw_decode(flight[position + len(prefix):])
                    nodes.append(node)
                    position += len(prefix) + consumed + 1
                self.assertEqual(nodes[0]["number"], int(expected["identity"].split(":")[1]))
                self.assertEqual(nodes[0]["type"], "PROGRAM")
                for index, (pair, child) in enumerate(zip(pairs, nodes[2]["children"])):
                    self.assertEqual(child["attr"]["index"], str(index + 1))
                    for side, field in enumerate(("input-ref", "output-ref")):
                        exchange = exchanges[1 + 2 * index + side]
                        self.assertEqual(exchange["url"], child["attr"][field])
                        self.assertEqual(exchange["status"], 200)
                        self.assertEqual((path.parent / exchange["body"]).read_bytes(), pair[("input", "answer")[side]].encode())
                if not pairs:
                    self.assertIn("no_samples", expected["warnings"])
        three = tomllib.loads((fixtures.ROOT / "three-examples/case.toml").read_text())
        self.assertEqual(len(three["exchange"]), 7)

    def test_builder_accepts_adapter_and_preserves_cr(self):
        with tempfile.TemporaryDirectory(prefix=".eolymp-bundle-", dir=REPO) as temporary:
            root = Path(temporary)
            case = root / "eolymp/ordinary"
            case.mkdir(parents=True)
            for file in (fixtures.ROOT / "ordinary").iterdir():
                (case / file.name).write_bytes(file.read_bytes())
            (case / "provenance.toml").write_text('source_url = "https://eolymp.com/problems/73"\n')
            data, lock = site_fixtures.build(root, "2026-12-20.0")
            files = site_fixtures.validate(data, lock)
            self.assertEqual(lock["cases"], 1)
            self.assertEqual(files["eolymp/ordinary/body-1.bin"], b"17 24\r\n")


if __name__ == "__main__":
    unittest.main()
