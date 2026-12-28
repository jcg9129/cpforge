"""Independent W7c receipt report and non-job event stream oracle."""
import copy
import json
from pathlib import Path
ROOT = Path(__file__).parent

def documents():
    empty = dict(schema=1, document="listen", platform="unix", port=27121,
                 cancelled=False, problems=[], batches=[])
    batch = dict(id="round", received=1, size=3)
    row = dict(identity="codeforces:954-g", title="G. Castle Defense", tests=1,
               outcome="committed", warnings=[], batch=batch)
    partial = dict(schema=1, document="listen", platform="unix", port=10043,
                   cancelled=True, problems=[row], batches=[batch.copy()])
    return [empty, partial]

def events():
    doc = documents()[1]
    return [dict(schema=1, document="event_stream", platform="unix", command="listen",
                 cpf_version="0.1.0", output=False),
            dict(event="problem_received", seq=1, problem=doc["problems"][0]),
            dict(event="report", report=doc)]

def validate(value):
    assert value["schema"] == 1 and value["document"] == "listen"
    assert value["platform"] in ["unix", "windows"]
    assert type(value["port"]) is int and 1 <= value["port"] <= 65535
    assert type(value["cancelled"]) is bool
    def batch(b):
        assert isinstance(b["id"], str) and 1 <= len(b["id"].encode()) <= 128
        assert type(b["size"]) is int and 1 <= b["size"] <= 10000
        assert type(b["received"]) is int and 0 <= b["received"] <= b["size"]
    seen = set()
    for b in value["batches"]:
        batch(b)
        assert b["id"] not in seen
        seen.add(b["id"])
    for p in value["problems"]:
        assert isinstance(p["identity"], str) and ":" in p["identity"]
        assert isinstance(p["title"], str) and 1 <= len(p["title"].encode()) <= 1024
        assert type(p["tests"]) is int and 0 <= p["tests"] <= 64
        assert p["outcome"] in ["committed", "unchanged", "failed"]
        assert isinstance(p["warnings"], list) and all(isinstance(w, str) for w in p["warnings"])
        if p["batch"] is not None:
            batch(p["batch"])
            assert p["batch"]["received"] >= 1

def verify():
    for name, expected in [("listen_documents.json", documents()), ("listen_events.json", events())]:
        raw = (ROOT / name).read_bytes()
        assert raw == json.dumps(expected, ensure_ascii=False, separators=(",", ":")).encode()
    for doc in documents():
        validate(doc)
    for field, replacement in [("schema", 2), ("port", 0), ("port", "27121"),
                               ("platform", "linux"), ("cancelled", 1)]:
        bad = copy.deepcopy(documents()[1]); bad[field] = replacement
        try:
            validate(bad)
        except AssertionError:
            pass
        else:
            raise AssertionError(f"accepted invalid {field}")
    print("listen: empty/partial reports and receipt event stream; invalid envelope vectors")

if __name__ == "__main__":
    verify()
