"""Independent source-copy wire oracle; run with python3 -B tests/verify_submit.py."""
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent / "fixtures" / "submit"
VID = "v-20261124T153012345Z-1a2b3c4d"
PATH = f"/workspace/.cpforge/submit/p/{VID}/files/main.cpp"


def summary(text, cap):
    raw = text.encode()
    return dict(head=dict(utf8=text[:cap]), len=str(len(raw)),
                truncated=len(raw) > cap, sha256=hashlib.sha256(raw).hexdigest())


def expected():
    digest = hashlib.sha256(b"source\n").hexdigest()
    encoded = (1).to_bytes(8, "little")
    for field in [b"main.cpp", digest.encode()]:
        encoded += len(field).to_bytes(8, "little") + field
    encoded += (7).to_bytes(8, "little")
    return dict(schema=1, document="submit", platform="unix", problem="local:p", submission=dict(
        mode="source_copy", id=VID, publication=dict(kind="published", current=True),
        preparation=dict(kind="selected"), path=summary(PATH, 1024), primary=summary("main.cpp", 128),
        files=[dict(path=summary("main.cpp", 128), sha256=digest, bytes="7")], files_count=1,
        bytes="7", inputs_sha256=hashlib.sha256(encoded).hexdigest(), tested=False,
        tool_version=None, judge=None, submit_url=None, clipboard=dict(kind="not_requested"),
        test_check=None, external_dir=None), warnings=[], warnings_dropped=0)


def verify_structural_bound():
    token = "x" * 32
    text = '"' * 129
    def native(cap):
        return dict(head=dict(utf8='"' * cap), len=str(2**64 - 1),
                    truncated=False, sha256="f" * 64)
    file = dict(path=native(128), sha256="f" * 64, bytes=str(2**64 - 1))
    value = dict(mode=token, id=VID,
                 publication=dict(kind=token, reason=token, message=text),
                 preparation=dict(kind=token, reason=token, path=native(128)),
                 path=native(1024), primary=native(128), files=[file] * 16,
                 files_count=2**32 - 1, bytes=str(2**64 - 1), inputs_sha256="f" * 64,
                 tested=False, tool_version=dict(kind=token, line=native(256)),
                 judge="x" * 64, submit_url=native(512),
                 clipboard=dict(kind=token, reason=token, message=text),
                 test_check=dict(kind=token, reasons=[token] * 4),
                 external_dir=dict(path=native(1024), state=token))
    size = lambda item: len(json.dumps(item, separators=(",", ":")).encode())
    assert size(file) == 515
    assert size(value) == 16809
    assert size(value) <= 16942 <= 17408
    print("Submission: structural maximum 16809 <= contract sum 16942 <= bound 17408")


def verify():
    raw = (ROOT / "submit.json").read_bytes()
    value = expected()
    assert json.loads(raw) == value
    assert json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode() == raw
    assert len(json.dumps(value["submission"], separators=(",", ":")).encode()) <= 17408
    print("submit: canonical source-copy document, native summaries, hashes, bounds")


if __name__ == "__main__":
    verify()
    verify_structural_bound()
