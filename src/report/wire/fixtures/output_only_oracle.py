"""Independent file-set report, framing, and reservation vectors (stdlib only)."""
import copy
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).parent
EMPTY = hashlib.sha256(b"").hexdigest()


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def summary(value):
    data = value.encode()
    return dict(head=dict(utf8=value), len=str(len(data)), truncated=False,
                sha256=hashlib.sha256(data).hexdigest())


def reports():
    original = json.loads((ROOT / "passing.json").read_bytes())
    values = []
    for kind, verdict, code in [("captured", "passed", 0), ("missing", "wrong_answer", 1),
                                ("too_large", "output_rejected", 1), ("io_error", "infrastructure", 10)]:
        value = copy.deepcopy(original)
        value.pop("persistence", None)
        value["problem"]["kind"] = "output_only"
        value["target"] = dict(kind="files", pattern=summary("outputs/{test}.out"), name="solution",
                               language=None, profile=None, debug=None, judge_limits=None, build_free=True, compare=dict(kind="tokens"),
                               check=dict(kind="compare", answer="file", scoring=dict(kind="pass_fail"),
                                          display="cpf", interactive=None, run_twice=None), io=None, run_deadline=None,
                               published_limits=None, local_limits=[])
        value["capture"] = dict(check=dict(kind="checked"), sources=[], sources_dropped=0,
                                support_files=[], support_files_dropped=0,
                                counts=dict(sources=0, support_files=0), bytes="0",
                                lists_sha256=hashlib.sha256(bytes(16)).hexdigest(), manifest="inputs/capture.json")
        value["executions"] = []
        test = value["tests"][0]
        test.update(solution=None, input_sha256=EMPTY, answer_sha256=EMPTY, executions=dict(first=0, count=0))
        test["class"] = None
        test["check"] = dict(kind="passed") if kind == "captured" else (
            dict(kind="failed", fail="wrong_answer", reason="missing_output", diag=None) if kind == "missing" else
            dict(kind="output_rejected", reason="output_too_large") if kind == "too_large" else
            dict(kind="check_error", os_error=5))
        test["verdict"] = dict(kind=verdict)
        if kind in ["missing", "too_large"]:
            test["verdict"]["reason"] = "missing_output" if kind == "missing" else "output_too_large"
        test["output_file"] = dict(source="submitted", kind=kind,
                                   path="inputs/outputs/a.out" if kind == "captured" else None,
                                   bytes="0" if kind == "captured" else "5" if kind == "too_large" else None,
                                   sha256=EMPTY if kind == "captured" else None, budget="4",
                                   os_error=5 if kind == "io_error" else None)
        result = value["result"]
        result.update(verdict=verdict, primary_verdict=verdict)
        result["pre_delivery_exit"]["code"] = code
        result["counts"]["primary"] = dict.fromkeys(result["counts"]["primary"], 0)
        for field in ["by_verdict", "by_class"]:
            result["counts"][field] = dict.fromkeys(result["counts"][field], 0)
        result["counts"]["by_verdict"][verdict] = 1
        value["fact"]["outcome"] = dict(kind="not_attempted", reason="not_completed")
        domain = b"cpf-fp-tests-v1"
        frame = (len(domain).to_bytes(8, "little") + domain + (1).to_bytes(8, "little")
                 + (1).to_bytes(8, "little") + b"a" + bytes(8) + b"\x01" + bytes(8))
        source = None if kind == "io_error" else fingerprint(
            "outputs/{test}.out", 4, [("a", "outputs/a.out", kind, b"")])
        value["fingerprints"] = dict(source=source, tests=hashlib.sha256(frame).hexdigest(), judge=None)
        values.append(value)
    return values


def fingerprint(pattern, cap, rows, windows=False):
    def u(value):
        return value.to_bytes(8, "little")
    def framed(data):
        return u(len(data)) + data
    data = framed(b"cpf-fp-output-only-v1") + framed(pattern.encode()) + u(cap) + u(len(rows))
    for test, path, kind, contents in rows:
        # Workspace framing uses slash-separated WTF-8, identical for portable paths.
        native = path.encode()
        data += framed(test.encode()) + framed(native)
        data += bytes([dict(missing=0, captured=1, too_large=2)[kind]])
        if kind == "captured":
            data += u(len(contents)) + hashlib.sha256(contents).digest()
        elif kind == "too_large":
            data += u(cap + 1)
    return hashlib.sha256(data).hexdigest()


def verify():
    expected = reports()
    assert (ROOT / "output_only_reports.json").read_bytes() == encode(expected)
    for report in expected:
        assert report["executions"] == [] and len(report["tests"]) == 1
        test = report["tests"][0]
        assert test["class"] is None and test["solution"] is None and test["passes"] is None
        assert test["output_file"]["source"] == "submitted"
        assert len(encode(report)) <= 163840 + 3776
    vectors = json.loads((ROOT / "output_only_fingerprints.json").read_bytes())
    for vector in vectors:
        rows = [(r["test"], r["path"], r["kind"], r["contents"].encode()) for r in vector["rows"]]
        assert fingerprint(vector["pattern"], vector["cap"], rows, vector["windows"]) == vector["sha256"]
    assert len({v["sha256"] for v in vectors}) == len(vectors) // 2
    for unix, windows in zip(vectors[:len(vectors) // 2], vectors[len(vectors) // 2:]):
        assert unix["sha256"] == windows["sha256"]
    largest = dict(source="submitted", kind="captured",
                   path="inputs/outputs/" + "x" * 64 + ".out",
                   bytes=str(2**64 - 2), sha256="f" * 64,
                   budget=str(2**64 - 2), os_error=None)
    assert len(largest["path"]) == 83
    # The amended row reserves an extra 512 bytes per test, independently
    # of solution execution counts or the collected-output allowance.
    assert len(encode(dict(output_file=largest))) <= 512
    from group_oracle import evaluate
    grouped = dict(scale=None, groups=[dict(name="all", points=90, policy="mean",
                                          requires=[], tests=["a", "b", "c"])],
                   selected=[dict(id="a", verdict="wrong_answer", score=None),
                             dict(id="b", verdict="output_rejected", score=None),
                             dict(id="c", verdict="passed", score=None)])
    result = evaluate(grouped)
    assert result["value"] == "30" and result["groups"][0]["state"] == "partial"
    assert 2 * (163840 + 3776 * 10000) == 75847680
    print("file targets: captured/missing/oversize/I/O reports, native mapping fingerprints, zero-execution bound")


if __name__ == "__main__":
    verify()
