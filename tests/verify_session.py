"""Session schema and pure mapping oracle; run with python3 -B tests/verify_session.py."""
import copy
import runpy
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ORACLE = runpy.run_path(str(ROOT / "src/report/wire/fixtures/verify.py"))


class SessionConformance(unittest.TestCase):
    def reject(self, reader, value):
        with self.assertRaises((AssertionError, KeyError, TypeError, ValueError)):
            reader(value)

    def test_encoder_vectors_and_size_rows(self):
        ORACLE["verify_sessions"]()

    def test_entry_rerun_with_and_without_session(self):
        reader = ORACLE["rerun_read"]
        original = dict(id="a", session=ORACLE["session_vectors"]()[0],
                        rerun=dict(of_job="20260101000000000-0123456789abcdef", of_index=2**32-1,
                                   of_test="a", reproduced=True))
        reader(original)
        for reproduced in [False, True, None]:
            value = copy.deepcopy(original)
            value["rerun"]["reproduced"] = reproduced
            value["session"] = None if reproduced is None else value["session"]
            reader(value)
        for key, invalid in [("of_job", "../bad"), ("of_index", -1), ("of_index", 2**32),
                             ("of_index", "1"), ("of_test", "b"), ("reproduced", "true")]:
            value = copy.deepcopy(original)
            value["rerun"][key] = invalid
            self.reject(reader, value)
        for key in original["rerun"]:
            value = copy.deepcopy(original)
            value["rerun"].pop(key)
            self.reject(reader, value)
        value = copy.deepcopy(original)
        value["session"] = None
        self.reject(reader, value)

    def test_memory_wire_boolean_stop_and_sampling_are_strict(self):
        event = next(v for v in ORACLE["session_fact_vectors"]() if v["kind"] == "root_exited")
        for bit in [False, True]:
            value = copy.deepcopy(event)
            value["memory_limit"] = bit
            ORACLE["session_fact"](value)
        for bit in [None, "true", 0, 1]:
            value = copy.deepcopy(event)
            value["memory_limit"] = bit
            self.reject(ORACLE["session_fact"], value)
        value = copy.deepcopy(event)
        value.pop("memory_limit")
        self.reject(ORACLE["session_fact"], value)
        stop = dict(kind="stop_requested", obs_seq=2, decision_pos=2, role="solution", cause=dict(kind="own_limit", limit="memory"))
        ORACLE["session_fact"](stop)
        reader = ORACLE["memory_measurement_read"]
        original = ORACLE["memory_vectors"]()[1]
        reader(original)
        for field, invalid in [("sampling", None), ("method", "x" * 34), ("kind", "peak_rss"), ("scope", "cgroup")]:
            value = copy.deepcopy(original)
            value[field] = invalid
            self.reject(reader, value)
        for field, invalid in [("interval_us", "9999"), ("samples", "0"), ("incomplete_samples", str(2**64)), ("interval_us", 10000)]:
            value = copy.deepcopy(original)
            value["sampling"][field] = invalid
            self.reject(reader, value)
        memory = dict(kind="memory_limit")
        mapped = ORACLE["session_mapping"](memory, dict(kind="exited", code=0), scale="100")
        self.assertEqual(mapped["verdict"], memory)
        self.assertEqual(mapped["score"], "0")

    def test_exhaustive_fact_kinds(self):
        reader = ORACLE["session_fact"]
        facts = ORACLE["session_fact_vectors"]()
        self.assertEqual({f["kind"] for f in facts}, set(ORACLE["FACT_MEMBERS"]))
        for kind in ["future", "ValidationDone", "authority", "", "started "]:
            self.reject(reader, dict(facts[0], kind=kind))
        for fact in facts:
            for key in ["obs_seq", "decision_pos"] + ORACLE["FACT_MEMBERS"][fact["kind"]]:
                value = copy.deepcopy(fact)
                value.pop(key)
                self.reject(reader, value)

    def test_string_tokens_reject_externally_tagged_objects(self):
        cases = [(ORACLE["session_read"], ORACLE["session_vectors"]() + ORACLE["session_size_vectors"]()),
                 (ORACLE["session_fact"], ORACLE["session_fact_vectors"]())]
        original_session = ORACLE["session_vectors"]()[0]
        for reader, originals in cases:
            for original in originals:
                reader(original)
                for path, invalid in ORACLE["object_string_vectors"](original):
                    with self.subTest(kind=original.get("kind", "session"), path=path):
                        self.reject(reader, invalid)
                        if reader is ORACLE["session_fact"]:
                            session = dict(original_session, facts=[invalid])
                            self.reject(ORACLE["session_read"], session)

    def test_nested_unknown_members_remain_accepted(self):
        value = ORACLE["session_size_vectors"]()[0]
        value["idle"] = dict(limit_us="1", elapsed_us="1", read=[], forwarded=[], queued=[])
        direction = value["directions"][0]
        for key in ["read", "forwarded", "discarded_over_cap", "delivery_incomplete", "queue_bytes"]:
            direction[key] = "1"
        direction["queue_records"] = 0
        for key in ["verdict", "decided_by", "transcript", "idle"]:
            value[key]["future"] = dict(arbitrary=[None, True, "token"])
        value["directions"][0]["future"] = True
        value["facts"][0]["future"] = True
        ORACLE["session_read"](value)

    def test_interactive_diagnostics_are_forbidden_even_without_a_check(self):
        for has_session in [False, True]:
            for has_check in [False, True]:
                for diagnostic in [False, True]:
                    value = dict(session={} if has_session else None,
                                 check={} if has_check else None, diagnostic=diagnostic)
                    if has_session and (has_check or diagnostic):
                        self.reject(ORACLE["session_test_fields"], value)
                    else:
                        ORACLE["session_test_fields"](value)

    def test_canonical_scores(self):
        for raw in ["00", "01", "1.0", "1.230", "0.000000000", "-0", "+1", "1e1", "1.", ".1", "1.1234567891", "99999999999999.999999999"]:
            value = ORACLE["session_vectors"]()[3]
            value["verdict"]["raw"] = raw
            self.reject(ORACLE["session_read"], value)
            fact = dict(kind="authority_complete", obs_seq=0, decision_pos=0,
                        result=dict(kind="scored", raw=raw, scale="1000000000"))
            self.reject(ORACLE["session_fact"], fact)
        for raw in ["0", "1", "0.000000001", "999999999.999999999", "1000000000"]:
            ORACLE["session_authority"](dict(kind="scored", raw=raw, scale="1000000000"))

    def test_missing_and_unknown_members(self):
        original = ORACLE["session_vectors"]()[3]
        reader = ORACLE["session_read"]
        for key in ORACLE["SESSION_MEMBERS"]:
            value = copy.deepcopy(original)
            value.pop(key)
            self.reject(reader, value)
        for parent, child in [("deadlines", "idle_us"), ("timing", "solution_cpu_us"), ("seeds", "solution"), ("verdict", "role"), ("decided_by", "fact")]:
            value = copy.deepcopy(original)
            value[parent].pop(child)
            self.reject(reader, value)
        for key in ["verdict", "decided_by", "transcript"]:
            value = copy.deepcopy(original)
            value[key]["kind"] = "future"
            self.reject(reader, value)
        reader(dict(original, future_member=True))  # §3.5

    def test_ten_fact_payloads_are_bounded(self):
        value = ORACLE["session_size_vectors"]()[0]
        self.assertEqual(len(value["facts"]), 17)
        self.assertLessEqual(len(ORACLE["encode"](value["facts"])), 13074)
        value["facts"].append(copy.deepcopy(value["facts"][0]))
        self.reject(ORACLE["session_read"], value)
        for text in ["x" * 257, "\0" * 43]:
            fact = dict(kind="infrastructure", obs_seq=0, decision_pos=0,
                        detail=dict(kind="judge_extraction", text=dict(text=text, truncated=True)), suppressed=0)
            self.reject(ORACLE["session_fact"], fact)

    def test_nested_vocabulary(self):
        for key, token in [("role", "validator"), ("class", "test_data_error"), ("reason", "future")]:
            value = ORACLE["session_vectors"]()[11]
            value["verdict"][key] = token
            self.reject(ORACLE["session_read"], value)
        for outcome in [dict(kind="ok", result=dict(kind="unverified")),
                        dict(kind="failed", **{"class": "crashed"}, reason="signal"),
                        dict(kind="checking_interrupted")]:
            fact = dict(kind="validation_done", obs_seq=0, decision_pos=0, role="interactor", outcome=outcome)
            self.reject(ORACLE["session_fact"], fact)

    def test_i03_through_i17(self):
        expected = ["passed", "wrong_answer", "presentation_error", "scored", "wall_deadline", "wall_deadline", "output_budget", "signal", "nonzero_exit", "session_limit", "idle", "checker_failed", "unchecked", "cancelled", "infrastructure", "internal_error"]
        for index, kind in enumerate(expected):
            session = ORACLE["session_vectors"]()[index]
            status = next(f["status"] for f in session["facts"] if f["kind"] == "root_exited" and f["role"] == "solution")
            for scale in [None, "100"]:
                outcome = ORACLE["session_mapping"](session["verdict"], status, scale=scale)
                self.assertEqual(outcome["verdict"]["kind"], kind)
                points = "100" if index == 0 else "12.5" if index == 3 else "0" if 1 <= index <= 10 else None
                self.assertEqual(outcome["score"], points if scale else None)
                self.assertIsNone(outcome["check"])
                self.assertFalse(outcome["diagnostic"])
                if index == 15:
                    self.assertEqual(outcome["internal"]["locus"], dict(kind="test", test="a"))

    def test_i01_i02_i19_i20(self):
        invalid = dict(kind="internal_policy_error")
        for reason in ["cancelled", "build_not_succeeded", "admission_closed", "submit_not_succeeded"]:
            outcome = ORACLE["session_mapping"](invalid, None, scale="100", pair_skip=reason)
            self.assertEqual(outcome["verdict"]["kind"], "cancelled" if reason == "cancelled" else "not_run")
            self.assertIsNone(outcome["score"])
            self.assertIsNone(outcome["internal"])
        for role in ["solution", "checker"]:
            outcome = ORACLE["session_mapping"](invalid, None, scale="100", transferred=role)
            self.assertEqual(outcome["verdict"], dict(kind="cancelled"))
            self.assertEqual(outcome["transferred"], dict(kind="transferred", role=role))
            self.assertIsNone(outcome["internal"])

    def test_i18_checker_coverage(self):
        coverage = ORACLE["session_checker_coverage"]
        self.assertEqual(coverage(dict(kind="started", role="checker")), dict(kind="started"))
        self.assertEqual(coverage(dict(kind="not_started", role="checker", reason=dict(kind="worker"))), dict(kind="not_started", reason="worker"))
        for reason in ["not_eligible", "cancelled"]:
            self.assertEqual(coverage(dict(kind="checker_skipped", reason=reason)), dict(kind="skipped", reason=reason))
        self.assertTrue(all(coverage(f) is None for f in ORACLE["session_vectors"]()[0]["facts"]))
        pair = ORACLE["session_vectors"]()[18]
        self.assertEqual(pair["facts"], [dict(kind="cancel_requested", obs_seq=0, decision_pos=0)])
        self.assertEqual(pair["decided_by"], dict(kind="transferred", role="solution"))


if __name__ == "__main__":
    unittest.main()
