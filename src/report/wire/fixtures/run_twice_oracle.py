"""Independent two-pass wire, precedence, and reservation vectors (stdlib only)."""
import copy
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).parent
EMPTY = hashlib.sha256(b"").hexdigest()
SCRIPT = b'#!/bin/sh\nprintf \'<result outcome="accepted"/>\' > "$4"\n'


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def preview(value):
    data = value.encode()
    return dict(head=dict(utf8=value), len=str(len(data)), truncated=False,
                sha256=hashlib.sha256(data).hexdigest())


def reports():
    original = json.loads((ROOT / "passing.json").read_bytes())
    original.pop("persistence", None)
    values = []
    for bridge, checker in [(False, False), (True, False), (True, True)]:
        value = copy.deepcopy(original)
        value["problem"]["kind"] = "run_twice"
        value["target"] = dict(kind="program", pattern=None, name="solution", language="python",
                               profile=None, debug=None, judge_limits=None, build_free=True, compare=dict(kind="tokens"),
                               check=dict(kind="checker" if checker else "compare", answer="file",
                                          scoring=dict(kind="pass_fail"), display="cpf", interactive=None,
                                          run_twice=dict(bridge=bridge, checker_run1=checker)),
                               io=None, run_deadline=None, published_limits=None, local_limits=[])
        roles = [("test", 1)] + ([("bridge", None)] if bridge else []) + [("test", 2)]
        if checker:
            roles.append(("checker", None))
        executions = []
        for index, (role, run) in enumerate(roles):
            execution = copy.deepcopy(original["executions"][0])
            name = f"r{index:05}"
            execution.update(index=index, stage="run" if run else role,
                             role=dict(kind=role, test="a"), run=name)
            if run:
                execution["role"]["pass"] = run
            else:
                execution["program"] = preview(role)
            for key in ["spec", "record"]:
                execution[key]["path"] = f"{name}/{key}.json"
            execution["summary"]["stdout"].update(eof=True, complete=True, file=f"{name}/out/stdout")
            executions.append(execution)
        value["executions"] = executions
        test = value["tests"][0]
        test.update(solution=None, passes=dict(run1=0, bridge=1 if bridge else None,
                                               run2=2 if bridge else 1),
                    input_sha256=EMPTY, answer_sha256=EMPTY,
                    executions=dict(first=0, count=len(executions)))
        for index, (role, run) in enumerate(roles):
            if run:
                continue
            test["judges"].append(dict(role=role, name=None, execution=index, profile="testlib",
                                        result=dict(kind="passed"), message=None, stderr=None,
                                        report=dict(path=f"r{index:05}/judge/report", bytes="28", encoding="utf_8")))
            path = role.encode()
            framing = ((1).to_bytes(8, "little") + len(path).to_bytes(8, "little") + path + bytes(8))
            capture = dict(check=dict(kind="checked"), sources=[preview(role)], sources_dropped=0,
                           support_files=[], support_files_dropped=0, counts=dict(sources=1, support_files=0),
                           bytes=str(len(SCRIPT)), lists_sha256=hashlib.sha256(framing).hexdigest(),
                           content_sha256=hashlib.sha256(framing[:-8] + len(SCRIPT).to_bytes(8, "little") + SCRIPT).hexdigest())
            value["roles"].append(dict(role=role, name=None, profile="testlib",
                                       origin=dict(kind="prebuilt", program=preview(role)), build=None,
                                       capture=capture, provenance=dict(kind="declared")))
        value["roles"].sort(key=lambda role: role["role"] != "checker")
        value["result"]["counts"]["primary"].update(planned=len(executions), started=len(executions))
        value["result"]["counts"]["by_class"]["exited_zero"] = len(executions)
        values.append(value)
    return values


def reduce(case):
    # The first eligible stage decides. Bridge authorisation never awards points.
    for stage in ["run1", "bridge", "run2", "checker"]:
        state = case.get(stage)
        if state in [None, "passed"]:
            continue
        if state == "unverified":
            return dict(verdict="unchecked", role=None)
        if stage in ["run1", "run2"]:
            return dict(verdict=state, role=None)
        if state in ["wrong_answer", "presentation_error"]:
            return dict(verdict=state, role=stage)
        if state in ["infrastructure", "cancelled"]:
            return dict(verdict=state, role=None)
        return dict(verdict="checker_failed", role=stage)
    return dict(verdict="passed", role=None)


def reductions():
    values = []
    for stage in ["run1", "bridge", "run2", "checker"]:
        states = (["nonzero_exit", "wall_deadline", "memory_limit", "cpu_time_limit", "output_budget",
                   "signal", "infrastructure", "cancelled", "unverified"] if stage.startswith("run") else
                  ["wrong_answer", "presentation_error", "fail", "points", "crashed", "infrastructure",
                   "cancelled", "unverified"])
        for state in states:
            case = dict(run1="passed", bridge="passed", run2="passed", checker="passed")
            case[stage] = state
            # Later skips are explicit and cannot replace the deciding stage.
            expected = reduce(case)
            order = ["run1", "bridge", "run2", "checker"]
            for later in order[order.index(stage) + 1:]:
                case[later] = "skipped"
            values.append(dict(input=case, expected=expected))
    values.append(dict(input=dict(run1="passed", run2="passed"), expected=dict(verdict="passed", role=None)))
    return values


def fingerprint():
    def integer(value):
        return value.to_bytes(8, "little")
    def framed(value):
        return integer(len(value)) + value
    config = dict(kind="compare", answer="file", scoring=dict(kind="pass_fail"), interactive=None,
                  run_twice=dict(bridge=True, checker_run1=False))
    data = framed(b"cpf-fp-judge-v1") + framed(encode(config))
    data += bytes([0, 0, 0, 1])  # absent checker/validator/interactor, present bridge
    data += framed(b"bridge") + framed(b"testlib") + bytes([1])  # prebuilt
    data += integer(1) + framed(b"bridge") + framed(b"B")
    data += integer(1) + framed(b"bridge") + integer(0)  # program and assets
    data += bytes([0, 0, 0]) + framed(b"none")
    return dict(config=config, bytes_hex=data.hex(), sha256=hashlib.sha256(data).hexdigest())


def verify():
    expected = reports()
    assert (ROOT / "run_twice_reports.json").read_bytes() == encode(expected)
    assert (ROOT / "run_twice_reductions.json").read_bytes() == encode(reductions())
    assert (ROOT / "run_twice_fingerprint.json").read_bytes() == encode(fingerprint())
    for row in reductions():
        assert reduce(row["input"]) == row["expected"]
    for value in expected:
        test = value["tests"][0]
        assert test["solution"] is test["session"] is test["output_file"] is None
        passes = test["passes"]
        assert value["executions"][passes["run1"]]["role"]["pass"] == 1
        assert value["executions"][passes["run2"]]["role"]["pass"] == 2
        if passes["bridge"] is not None:
            assert passes["run1"] < passes["bridge"] < passes["run2"]
            assert test["judges"][0]["role"] == "bridge"
        for execution in value["executions"]:
            assert execution["summary"]["stdout"]["complete"]
        assert len(encode(value)) <= 163840 + len(value["executions"]) * 11264 + 28672
    refs = dict(solution=None, passes=dict(run1=2**32-1, bridge=2**32-1, run2=2**32-1))
    assert len(encode(refs)) <= 256
    per_test = 3584 + 2560 + 2 * 11264
    assert per_test == 28672
    bound = 163840 + 5004 * 11264 + 1000 * per_test
    assert 2 * bound == 170401792 < 272 * 1024**2
    print("two-pass: three full wire reports, 35 independent reductions, pass refs and 170401792-byte reservation")


if __name__ == "__main__":
    verify()
