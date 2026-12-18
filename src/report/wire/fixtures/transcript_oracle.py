"""Independent format-2/3 transport vectors; standard library only."""
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).parent


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def vectors():
    events = []

    def event(kind, direction, **fields):
        events.append(dict(seq=str(len(events)), at_us="0", kind=kind,
                           direction=direction, **fields))

    def forward(direction, offset, count, observed, delivered):
        event("forward", direction, offset=str(offset), bytes=count,
              s_observed=str(observed), s_delivered=str(delivered))

    def close(direction, offset, reason, observed, delivered):
        event("close", direction, offset=str(offset), reason=reason,
              s_observed=str(observed), s_delivered=str(delivered))

    event("read", "s_to_i", offset="0", bytes=6)
    event("read", "i_to_s", offset="0", bytes=4)
    forward("s_to_i", 0, 2, 6, 0)
    forward("i_to_s", 0, 1, 6, 2)
    forward("s_to_i", 2, 1, 6, 2)
    forward("i_to_s", 1, 2, 6, 3)
    event("eof", "i_to_s", offset="4")
    event("root_exit", None, side="interactor",
          termination=dict(kind="exited", code=0, ntstatus=None))
    forward("i_to_s", 3, 1, 6, 3)
    close("i_to_s", 4, "eof", 6, 3)
    event("eof", "s_to_i", offset="6")
    close("s_to_i", 3, "teardown", 6, 3)
    event("root_exit", None, side="solution",
          termination=dict(kind="signalled", signal=15, core_dumped=False))
    lines = b"".join(encode(event) + b"\n" for event in events)
    meta = dict(schema=2, mode="session", idle_us="1000000", complete=True,
                events=str(len(events)), s_read="6", i_read="4",
                s_forwarded="3", i_forwarded="4",
                events_sha256=hashlib.sha256(lines).hexdigest(),
                s_sha256=hashlib.sha256(b"abcdef").hexdigest(),
                i_sha256=hashlib.sha256(b"UVWX").hexdigest())
    return dict(events=events, meta=meta)


def persistent_vectors():
    vector = vectors()
    # A case ends while S stays alive: retain only I's root exit and replace
    # S EOF/close/exit by the boundary, including bytes I did not consume.
    events = vector["events"][:10]
    events.append(dict(seq="10", at_us="0", kind="boundary", direction="s_to_i",
                       offset="3", unconsumed="4", s_observed="6", s_delivered="3"))
    lines = b"".join(encode(event) + b"\n" for event in events)
    meta = dict(schema=3, mode="session", persistent=dict(session=0, position=1),
                **{k: v for k, v in vector["meta"].items() if k not in ["schema", "mode"]})
    meta["events"] = str(len(events))
    meta["events_sha256"] = hashlib.sha256(lines).hexdigest()
    return dict(events=events, meta=meta)


def verify():
    expected = vectors()
    actual = json.loads((ROOT / "transcript_vectors.json").read_bytes())
    assert encode(actual) == encode(expected)
    assert all(len(encode(event)) + 1 <= 512 for event in actual["events"])
    assert len(encode(actual["meta"])) <= 1024
    assert 2 * (1024 * 1024 + (65536 + 64 + 1) * 512) + 1024 == 69273600
    persistent = persistent_vectors()
    actual_persistent = json.loads((ROOT / "persistent_transcript_vectors.json").read_bytes())
    assert encode(actual_persistent) == encode(persistent)
    assert all(len(encode(event)) + 1 <= 512 for event in persistent["events"])
    assert len(encode(persistent["meta"])) <= 1024
    assert persistent["events"][-1]["kind"] == "boundary"
    assert not any(e.get("side") == "solution" for e in persistent["events"])
    print("transcripts: independent partial-prefix order, counters, EOF/close, raw and event hashes, format-3 boundary and membership, reservation")


if __name__ == "__main__":
    verify()
