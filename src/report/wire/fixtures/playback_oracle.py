"""Independent diagnostic replay section vectors and its 2 KiB bound."""
import json
import copy
from pathlib import Path

ROOT = Path(__file__).parent


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def vectors():
    records = []
    for kind in ["job", "failure"]:
        source = dict(kind=kind,
                      job="00000000000000000-0000000000000000" if kind == "job" else None,
                      test="a" if kind == "job" else None,
                      run="r00000" if kind == "job" else "18446744073709551615.candidate",
                      failure="f-0123456789abcdef0123456789abcdef-18446744073709551615-18446744073709551615" if kind == "failure" else None,
                      transcript_sha256="f" * 64)
        for outcome, offset, expected, actual, observed, delivered, matches in [
            (None, None, None, None, 0, 0, None),
            ("matched", None, None, None, 6, 3, True),
            ("diverged", 3, 100, 255, 9, 3, False),
            ("extra_output", 6, None, 0, 8, 3, True),
            ("premature_eof", 3, 100, None, 3, 0, None),
            ("stalled", None, None, None, 2, 0, False),
        ]:
            trace = dict(kind="complete", format=2, dir="r00001/transcript") if outcome else dict(kind="unavailable", format=None)
            records.append(dict(mode="transcript", source=source, eager=kind == "failure",
                                idle_us="1000000", outcome=outcome,
                                offset=str(offset) if offset is not None else None,
                                expected_byte=expected, actual_byte=actual,
                                s_bytes=str(observed), i_bytes=str(delivered),
                                termination_matches=matches,
                                recorded_termination=dict(kind="exited", code=0, ntstatus=None),
                                execution=1, transcript=trace))
    return records


def reports():
    records = []
    for kind in ["job", "failure"]:
        report = json.loads((ROOT / "interactive_report.json").read_bytes())
        report.pop("persistence", None)
        for key in ["tests", "aggregates", "roles", "hooks"]:
            report[key] = []
        report["fact"] = None
        report["executions"] = report["executions"][:1]
        report["executions"][0]["role"] = dict(kind="raw")
        report["capture"] = report["fingerprints"] = None
        summary = report["executions"][0]["summary"]
        summary["stdout"].update(observed="6", stored="6", eof=True, complete=True,
                                 file="r00000/out/stdout")
        summary["stderr"].update(eof=True, complete=True, file="r00000/out/stderr")
        result = report["result"]
        result["verdict"] = result["primary_verdict"] = "diagnostic"
        result["pre_delivery_exit"]["code"] = 0
        counts = result["counts"]
        counts["primary"].update(planned=1, started=1, admitted=0)
        counts["tests"] = 0
        counts["by_class"]["exited_zero"] = 1
        for key in counts["by_verdict"]:
            counts["by_verdict"][key] = 0
        replay = copy.deepcopy(next(v for v in vectors() if v["source"]["kind"] == kind and v["outcome"] == "matched"))
        replay["execution"] = 0
        replay["transcript"]["dir"] = "r00000/transcript"
        report["replay"] = replay
        if kind == "failure":
            report["command"] = report["job"]["kind"] = "stress"
            report["stress"] = dict(mode="replay_transcript", shrink=None,
                effective_judge=dict(kind="interactive", overrides_ignored=True, groups_applicable=False),
                shape="interactive", seeds=dict(start="37", last=None), budget=None,
                stop=dict(reason="replay_transcript", iteration=None),
                iterations=dict(admitted="0", retired="0", saved=0, promoted=0, not_saved="0"),
                runs="0", captured_bytes="0", binaries_bytes="0", classes=[], failures=[],
                failures_dropped="0", timing=[], replay=None, cleanup_failed=None)
        records.append(report)
    return records


def verify():
    expected = [encode(value) for value in vectors()]
    actual = (ROOT / "playback_vectors.jsonl").read_bytes().splitlines()
    assert actual == expected
    assert all(len(line) <= 2048 for line in actual)
    for record in vectors():
        record["source"] = dict(record["source"])
        if record["source"]["kind"] == "job":
            record["source"]["test"] = "x" * 64
        for key in ["s_bytes", "i_bytes", "idle_us", "offset"]:
            record[key] = str(2**64 - 1)
        record["execution"] = 2**32 - 1
        record["transcript"] = dict(kind="failed", format=2, error='"' * 128,
                                    at_offset=str(2**64 - 1))
        assert len(encode(record)) <= 2048
    full = json.loads((ROOT / "playback_reports.json").read_bytes())
    assert full == reports()
    for report in full:
        assert report["tests"] == [] and report["fact"] is None
        assert report["roles"] == [] and report["aggregates"] == [] and report["hooks"] == []
        replay = report["replay"]
        execution = report["executions"][replay["execution"]]
        assert execution["role"] == dict(kind="raw")
        assert replay["transcript"]["dir"] == execution["run"] + "/transcript"
        assert len(encode(replay)) <= 2048
        assert report["result"]["pre_delivery_exit"]["code"] == 0
        if report["stress"] is not None:
            stress = report["stress"]
            assert stress["mode"] == stress["stop"]["reason"] == "replay_transcript"
            assert stress["seeds"] == dict(start="37", last=None)
            assert all(stress[k] is None for k in ["budget", "replay", "shrink"])
            assert all(stress[k] == [] for k in ["classes", "failures", "timing"])
            assert all(stress[k] == "0" for k in ["runs", "captured_bytes", "binaries_bytes", "failures_dropped"])
    print("playback: 12 source/outcome/null vectors, test/stress report envelopes, and 2 KiB section bound")


if __name__ == "__main__":
    verify()
