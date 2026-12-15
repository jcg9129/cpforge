"""Independent diagnostic replay section vectors and its 2 KiB bound."""
import json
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
    print("playback: 12 independent source/outcome/null vectors and 2 KiB section bound")


if __name__ == "__main__":
    verify()
