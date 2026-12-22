"""Offline coverage and command selection checks for CI sharding."""

from collections import Counter
from contextlib import redirect_stderr, redirect_stdout
import io
import json
import unittest
from unittest.mock import patch

import ci_test_shard as shard


def metadata():
    names = {
        "cli_fetch_transaction", "cli_archive", "cli_interactive", "cli_stress",
        "job_engine_linux", "session_linux", "cli_submit_stage", "cli_organisation",
        "cli_cmd", "cli_test_run", "fixture", "storage",
    }
    return {
        "workspace_members": ["root", "helper"],
        "packages": [
            {"id": "root", "name": "cpforge", "targets": [
                {"kind": ["test"], "name": name} for name in sorted(names)
            ] + [{"kind": [kind], "name": kind}
                 for kind in ("lib", "bin", "example", "bench", "custom-build")]},
            {"id": "helper", "name": "cpf-fixture", "targets": [
                {"kind": ["test"], "name": "fixture"},
                {"kind": ["test"], "name": "helper_only"},
            ]},
            {"id": "dependency", "name": "external", "targets": [
                {"kind": ["test"], "name": "not_a_member"},
            ]},
        ],
    }


class ShardTests(unittest.TestCase):
    def test_each_os_lane_set_partitions_every_workspace_test(self):
        data = metadata()
        expected = shard.inventory(data)
        self.assertIn(("cpf-fixture", "helper_only"), expected)
        self.assertNotIn(("external", "not_a_member"), expected)
        for remainder, named in shard.LANE_SETS.items():
            with self.subTest(remainder=remainder):
                counts = Counter()
                for lane in (*named, remainder):
                    targets, selectors = shard.lane_plan(data, lane)
                    counts.update(targets)
                    selected_names = {selectors[i + 1] for i, value in enumerate(selectors)
                                      if value == "--test"}
                    # Model Cargo's workspace-wide name matching, including
                    # member-only names and the two targets called fixture.
                    self.assertEqual(targets, {t for t in expected if t[1] in selected_names})
                    for selector in ("--bins", "--example", "--bench"):
                        self.assertEqual(selector in selectors, lane == remainder)
                    for flag in ("--lib", "--examples", "--benches"):
                        self.assertNotIn(flag, selectors)
                self.assertEqual(counts, Counter({target: 1 for target in expected}))
                _, selectors = shard.lane_plan(data, remainder)
                self.assertEqual(selectors.count("fixture"), 1)

    def test_new_unknown_tests_automatically_land_in_each_remainder(self):
        data = metadata()
        data["packages"][1]["targets"].append({"kind": ["test"], "name": "new_test"})
        for remainder, named in shard.LANE_SETS.items():
            self.assertIn(("cpf-fixture", "new_test"), shard.lane_plan(data, remainder)[0])
            for lane in named:
                self.assertNotIn(("cpf-fixture", "new_test"), shard.lane_plan(data, lane)[0])

    def test_unknown_lane(self):
        with self.assertRaisesRegex(ValueError, "unknown lane"):
            shard.lane_plan(metadata(), "typo")
        with patch.object(shard.subprocess, "check_output") as cargo, redirect_stderr(io.StringIO()):
            self.assertEqual(shard.main(["typo"]), 2)
        cargo.assert_not_called()

    def test_missing_binary_is_an_error_in_both_os_sets(self):
        data = metadata()
        data["packages"][0]["targets"] = [
            t for t in data["packages"][0]["targets"] if t["name"] != "cli_fetch_transaction"
        ]
        for remainder in shard.LANE_SETS:
            with self.assertRaisesRegex(ValueError, "missing test binaries: cli_fetch_transaction"):
                shard.lane_plan(data, remainder)

    def test_overlap_is_an_error_within_an_os_set(self):
        with patch.dict(shard.NAMED_LANES, archive={"cli_fetch_transaction"}):
            with self.assertRaisesRegex(ValueError, "overlapping named lanes"):
                shard.lane_plan(metadata(), "rest")

    def test_runner_uses_locked_metadata_and_preserves_cargo_failure(self):
        with patch.object(shard.subprocess, "check_output", return_value=json.dumps(metadata())) as cargo:
            with patch.object(shard.subprocess, "call", return_value=17) as run:
                with redirect_stdout(io.StringIO()) as output:
                    self.assertEqual(shard.main(["rest"]), 17)
        cargo.assert_called_once_with(
            ["cargo", "metadata", "--format-version=1", "--no-deps", "--locked"], text=True,
        )
        targets, selectors = shard.lane_plan(metadata(), "rest")
        run.assert_called_once_with([
            "cargo", "test", "--workspace", "--all-features", "--no-fail-fast", "--locked",
            *selectors,
        ])
        for package, name in targets:
            self.assertIn(f"{package}::{name}", output.getvalue())

    def test_every_lane_set_runs_the_library_exactly_once(self):
        data = metadata()
        for unit, remainder in shard.UNIT_LANES.items():
            with self.subTest(unit=unit):
                lanes = (unit, remainder, *shard.LANE_SETS[remainder])
                selectors = [shard.lane_plan(data, lane)[1] for lane in lanes]
                self.assertEqual(shard.lane_plan(data, unit), (set(), ["--lib"]))
                self.assertEqual(sum(s.count("--lib") for s in selectors), 1)
                for target in ("--bins", "--example", "--bench"):
                    self.assertEqual(sum(s.count(target) for s in selectors), 1)
                # The bench-flag selectors would also pick up the library.
                self.assertFalse(any("--benches" in s or "--examples" in s for s in selectors))
                remainder_selectors = shard.lane_plan(data, remainder)[1]
                self.assertEqual(remainder_selectors[:5],
                                 ["--bins", "--example", "example", "--bench", "bench"])

    def test_unit_lanes_build_the_fixture_binary_and_run_only_the_library(self):
        with patch.object(shard.subprocess, "check_output", return_value=json.dumps(metadata())):
            with patch.object(shard.subprocess, "call", return_value=0) as run:
                with redirect_stdout(io.StringIO()):
                    self.assertEqual(shard.main(["unit"]), 0)
        self.assertEqual(run.call_args_list[0].args[0][:2], ["cargo", "build"])
        self.assertEqual(run.call_args_list[1].args[0],
                         ["cargo", "test", "--workspace", "--all-features", "--no-fail-fast",
                          "--locked", "--lib"])

    def test_named_lanes_build_the_fixture_binary_first(self):
        with patch.object(shard.subprocess, "check_output", return_value=json.dumps(metadata())):
            for lane, build_status, calls in (("fetch-engine", 0, 2), ("heavy", 0, 2), ("archive", 3, 1)):
                with self.subTest(lane=lane):
                    with patch.object(shard.subprocess, "call", return_value=build_status) as run:
                        with redirect_stdout(io.StringIO()):
                            self.assertEqual(shard.main([lane]), build_status)
                    self.assertEqual(run.call_count, calls)
                    self.assertEqual(run.call_args_list[0].args[0],
                                     ["cargo", "build", "--locked", "-p", "cpf-fixture", "--bin", "cpf-fixture"])
                    if calls == 2:
                        self.assertEqual(run.call_args_list[1].args[0][:2], ["cargo", "test"])


if __name__ == "__main__":
    unittest.main()
