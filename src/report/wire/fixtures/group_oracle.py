"""Independent rational oracle for group scores, selection, dependencies and bounds."""
import json
from fractions import Fraction
from pathlib import Path

ROOT = Path(__file__).parent
UNIT = 10**9


def decimal(units):
    whole, fraction = divmod(units, UNIT)
    return str(whole) + (f".{fraction:09d}".rstrip("0") if fraction else "")


def evaluate(case):
    groups = case["groups"]
    selected = case["selected"]
    by_id = {test["id"]: i for i, test in enumerate(selected)}
    fractions = []
    for test in selected:
        if case["scale"] is not None:
            fractions.append(None if test["score"] is None else Fraction(test["score"]) / case["scale"])
        else:
            fractions.append(Fraction(1) if test["verdict"] == "passed" else Fraction(0) if test["verdict"] in ["wrong_answer", "output_rejected", "presentation_error", "wall_deadline", "cpu_time_limit", "session_limit", "idle", "output_budget", "memory_limit", "signal", "nonzero_exit"] else None)
    rows = {}
    counted = {}

    def row(name):
        if name in rows:
            return rows[name]
        group = next(g for g in groups if g["name"] == name)
        prerequisites = [row(n) for n in group["requires"]]
        indices = sorted(by_id[t] for t in group["tests"] if t in by_id)
        values = [fractions[i] for i in indices]
        counted[name] = all(t in by_id for t in group["tests"])
        if not counted[name] or None in values or any(g["state"] == "incomplete" for g in prerequisites):
            state, value = "incomplete", None
        elif any(g["state"] != "full" for g in prerequisites):
            state, value = "blocked", 0
        else:
            aggregate = min(values) if group["policy"] == "min" else sum(values) / len(values)
            state = "full" if all(v == 1 for v in values) else "partial" if aggregate else "zero"
            rational = UNIT * group["points"] * aggregate
            value = rational.numerator // rational.denominator
        result = {k: group[k] for k in ["name", "points", "policy", "requires"]}
        result.update(tests=indices, state=state)
        if value is not None:
            result["value"] = decimal(value)
        rows[name] = result
        return result

    ordered = [row(g["name"]) for g in groups]
    selection = "complete" if all(counted.values()) else "partial"
    if not selected:
        return dict(kind="no_tests", selection=selection, groups=ordered)
    included = [g for g in ordered if counted[g["name"]]]
    if any(g["state"] == "incomplete" for g in included):
        return dict(kind="incomplete", aggregation="groups", missing=fractions.count(None), full=False, selection=selection, groups=ordered)
    value = sum(int(Fraction(g["value"]) * UNIT) for g in included)
    maximum = sum(g["points"] * UNIT for g in included)
    return dict(kind="points", aggregation="groups", value=decimal(value), max=decimal(maximum), full=selection == "complete" and all(g["state"] == "full" for g in included), selection=selection, groups=ordered)


def verify_sizes():
    vectors = json.loads((ROOT / "subtask_size_vectors.json").read_text())

    def size(value):
        return len(json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode())

    assert vectors["role"]["name"] == vectors["judge"]["name"]
    assert len(vectors["role"]["name"].encode()) == 64
    assert size(vectors["role"]) <= 22 * 1024
    assert size(vectors["judge"]) <= 11 * 1024
    assert size(vectors["override"]) <= 1024
    group = vectors["group"]
    assert len(group["requires"]) == 63
    assert group["tests"] == list(range(10000))
    assert size(group) <= 5 * 1024 + 12 * len(group["tests"])
    for vector in vectors["bounds"]:
        per_test = (3 * 1024 + 512 + vector["overrides"] * 1024
                    + vector["validator"] * 2560 + vector["judges"] * 11 * 1024
                    + vector["interactive"] * 19 * 1024 + vector["output_file"] * 192)
        bound = (160 * 1024 + vector["named_roles"] * 22 * 1024
                 + vector["groups"] * 5 * 1024 + vector["group_members"] * 12
                 + vector["planned"] * 11 * 1024 + vector["tests"] * per_test
                 + vector["aggregates"] * 256)
        assert bound == vector["bound"]
        assert 2 * bound == vector["reservation"] <= 272 * 1024**2


def verify():
    vectors = json.loads((ROOT / "group_scores.json").read_text())
    for case in vectors:
        assert evaluate(case) == case["expected"], case["name"]
    names = [f"g{i:02}" + "x" * 61 for i in range(1, 65)]
    prefix = f"group {names[-1]}: blocked 0/1000000000; blocked by "
    for keep in range(63, -1, -1):
        tail = "" if keep == 63 else (", " if keep else "") + f"… (+{63-keep} more)"
        line = prefix + ", ".join(names[:keep]) + tail + "\n"
        if len(line.encode()) <= 512:
            assert f"(+{63-keep} more)" in line
            break
    # Exact report reservation vector, independent of execution and judged-test caps.
    bound = 160 * 1024 + 64 * 5 * 1024 + 12 * 10000 + 10000 * (11 * 1024 + 4 * 1024 + 512 + 256)
    assert bound == 161891520
    assert 2 * bound == 323783040 > 272 * 1024**2
    assert bound + 16 * 22 * 1024 == 162251968
    assert 64 * 10**9 * UNIT == 64_000_000_000_000_000_000
    verify_sizes()
    print(f"groups: {len(vectors)} exact rational/state/selection vectors; bounded 63-prerequisite line; metadata sizes and report reservation")


if __name__ == "__main__":
    verify()
