"""Independent W5a tabs document reconstruction and malformed-vector checks."""
import copy
import json
from pathlib import Path

ROOT = Path(__file__).parent


def documents():
    empty = dict(schema=1, document="tabs", platform="unix", current=None, tabs=[])
    rows = [dict(n=1, kind="problem", ref="local:A", name="A", missing=False, status="solved"),
            dict(n=2, kind="contest", ref="round", name="round", missing=False, status=None),
            dict(n=3, kind="problem", ref="local:gone", name="local:gone", missing=True, status=None)]
    rows.extend(dict(n=n, kind="problem", ref=f"local:p{n}", name=f"p{n}", missing=False, status=None)
                for n in range(4, 10))
    return [empty, dict(schema=1, document="tabs", platform="unix", current=2, tabs=rows)]


def validate(value):
    assert value["schema"] == 1 and value["document"] == "tabs"
    assert value["platform"] in ["unix", "windows"]
    rows = value["tabs"]
    assert len(rows) <= 9
    current = value["current"]
    assert current is None or (type(current) is int and 1 <= current <= len(rows))
    seen = set()
    for n, row in enumerate(rows, 1):
        assert type(row["n"]) is int and row["n"] == n
        assert row["kind"] in ["problem", "contest"]
        assert isinstance(row["ref"], str) and row["ref"]
        assert isinstance(row["name"], str) and row["name"]
        assert type(row["missing"]) is bool
        assert row["status"] is None or isinstance(row["status"], str)
        assert not (row["missing"] or row["kind"] == "contest") or row["status"] is None
        key = (row["kind"], row["ref"])
        assert key not in seen
        seen.add(key)


def verify():
    expected = documents()
    raw = (ROOT / "tabs_documents.json").read_bytes()
    assert raw == json.dumps(expected, ensure_ascii=False, separators=(",", ":")).encode()
    for value in expected:
        validate(value)
    mutations = [(["schema"], 2), (["current"], 10), (["current"], 0),
                 (["tabs", 0, "n"], 2), (["tabs", 1, "status"], "solved"),
                 (["tabs", 2, "status"], "solved"), (["tabs", 3, "ref"], "local:A")]
    for path, replacement in mutations:
        bad = copy.deepcopy(expected[1])
        node = bad
        for part in path[:-1]:
            node = node[part]
        node[path[-1]] = replacement
        try:
            validate(bad)
        except AssertionError:
            pass
        else:
            raise AssertionError(f"accepted invalid tabs vector: {path}")
    print("tabs: empty and nine-entry documents; positions, current, duplicates, missing and contest status")


if __name__ == "__main__":
    verify()
