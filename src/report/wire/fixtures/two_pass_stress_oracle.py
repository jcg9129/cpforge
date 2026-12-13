"""Independent stress pipeline order and terminal-class vectors (stdlib only)."""
import json
from pathlib import Path

ROOT = Path(__file__).parent
ORDER = ["generator", "validator", "brute_run1", "brute_bridge", "brute_run2",
         "brute_checker", "candidate_run1", "candidate_bridge", "candidate_run2",
         "candidate_checker"]


def vectors():
    rows = []
    for side in ["brute", "candidate"]:
        for stage in ["run1", "bridge", "run2", "checker"]:
            role = side + "_" + stage
            outcomes = ["nonzero_exit", "wall_deadline", "memory_limit", "cpu_time_limit"] if stage.startswith("run") else ["wrong_answer", "presentation_error", "declared_fail", "signal", "report_malformed"]
            if stage == "checker":
                outcomes.append("score_below_scale" if side == "brute" else "score_below_threshold")
            outcomes.append("checking_unverified")
            for reason in outcomes:
                judge_failed = reason == "checking_unverified" or stage in ["bridge", "checker"] and reason in ["declared_fail", "signal", "report_malformed"]
                cls = "judge_failure" if judge_failed else "oracle_failure" if side == "brute" else "candidate_failure"
                rows.append(dict(role=role, reason=reason, **{"class": cls}, runs=ORDER[:ORDER.index(role) + 1]))
    return rows


def verify():
    expected = vectors()
    assert json.loads((ROOT / "two_pass_stress_vectors.json").read_bytes()) == expected
    for row in expected:
        assert row["runs"][-1] == row["role"] and len(row["runs"]) <= 10
        if row["role"].startswith("brute_"):
            assert not any(role.startswith("candidate_") for role in row["runs"])
    print(f"two-pass stress: {len(expected)} independent terminal-class/order vectors")


if __name__ == "__main__":
    verify()
