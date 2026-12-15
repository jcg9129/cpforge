"""Independent submission wire oracle; run with python3 -B tests/verify_submit.py."""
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
        target_kind="program", files_pattern=None, mode="source_copy", id=VID, publication=dict(kind="published", current=True),
        preparation=dict(kind="selected"), path=summary(PATH, 1024), primary=summary("main.cpp", 128),
        files=[dict(path=summary("main.cpp", 128), sha256=digest, bytes="7")], files_count=1,
        bytes="7", inputs_sha256=hashlib.sha256(encoded).hexdigest(), tested=False,
        tool_version=None, judge=None, submit_url=None, clipboard=dict(kind="not_requested"),
        test_check=None, external_dir=None), warnings=[], warnings_dropped=0)


def expected_stage():
    # The ordinary report vector supplies the shared envelope. Stage-specific
    # populations, indices, hashes and summaries are constructed independently.
    import copy
    value = json.loads((ROOT.parents[2] / "src/report/wire/fixtures/passing.json").read_bytes())
    value["command"] = "submit_prep"
    value["job"]["kind"] = "submit"
    value["fact"] = None
    value["target"] = dict(kind="program", pattern=None, name="solution", language="python", profile=None, build_free=True,
        compare=dict(kind="tokens"), check=dict(kind="compare", answer="file",
        scoring=dict(kind="pass_fail"), display="cpf", interactive=None, run_twice=None), io=None,
        run_deadline=dict(us="3", source="configured"), published_limits=None, local_limits=[])
    file = dict(path=summary("main.py", 128), sha256=hashlib.sha256(b"pass\n").hexdigest(), bytes="5")
    encoded = (1).to_bytes(8, "little")
    for field in [b"main.py", file["sha256"].encode()]:
        encoded += len(field).to_bytes(8, "little") + field
    encoded += (5).to_bytes(8, "little")
    lists = (1).to_bytes(8, "little") + (7).to_bytes(8, "little") + b"main.py" + (0).to_bytes(8, "little")
    value["capture"] = dict(check=dict(kind="checked"), sources=[summary("main.py", 128)],
        sources_dropped=0, support_files=[], support_files_dropped=0, counts=dict(sources=1, support_files=0),
        bytes="5", lists_sha256=hashlib.sha256(lists).hexdigest(), manifest="inputs/capture.json")
    original = value["executions"][0]
    executions = []
    for i, stage in enumerate(["submit_probe", "submit", "run"]):
        execution = copy.deepcopy(original)
        execution["index"] = i
        execution["stage"] = stage
        execution["role"] = dict(kind=stage) if i < 2 else dict(kind="test", test="a")
        execution["run"] = f"r{i:05}"
        execution["spec"]["path"] = f"r{i:05}/spec.json"
        execution["record"]["path"] = f"r{i:05}/record.json"
        executions.append(execution)
    value["executions"] = executions
    value["tests"][0]["executions"]["first"] = 2
    value["tests"][0]["solution"] = 2
    value["result"]["counts"]["primary"].update(planned=3, started=3)
    value["result"]["counts"]["by_class"]["exited_zero"] = 3
    value["submission"] = dict(mode="stage", id=VID, publication=dict(kind="published", current=True),
        preparation=dict(kind="selected"), path=summary(f"/workspace/.cpforge/submit/a/{VID}/files/main.py", 1024),
        primary=summary("main.py", 128), files=[file], files_count=1, bytes="5",
        target_kind="program", files_pattern=None, inputs_sha256=hashlib.sha256(encoded).hexdigest(), tested=True,
        tool_version=dict(kind="pinned", line=summary("distill 1.4.2", 256)), judge=None, submit_url=None,
        clipboard=dict(kind="not_requested"), test_check=dict(kind="checked"),
        external_dir=dict(path=summary("/tmp/cpforge-submit-0123456789abcdef0123456789abcdef", 1024), state="removed"))
    return value


def verify_stage():
    raw = (ROOT / "submit_stage.json").read_bytes()
    value = expected_stage()
    assert list(value)[-3:] == ["refusal", "stress", "replay"]
    assert value["replay"] is None
    assert json.loads(raw) == value
    assert json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode() == raw
    assert len(json.dumps(value["submission"], separators=(",", ":")).encode()) <= 20 * 1024
    assert value["fact"] is None
    assert value["tests"][0]["executions"] == dict(first=2, count=1)
    print("submit_stage: canonical job report, stage populations, capture and artifact hashes, external state")


def verify_manifest_size():
    header = ('schema = 1\n'
              f'id = "{VID}"\n'
              'problem = "local:p"\n'
              'created_at = "2026-11-24T15:30:12.345Z"\n'
              'mode = "source_copy"\n'
              'tested = false\n'
              'target_kind = "program"\n'
              'language = "cpp"\n')
    directories = "/".join(f"d{k}" + "x" * 238 for k in range(9))
    paths = [f"{directories}/f{i:03}" + "y" * 247 for i in range(256)]
    assert all(len(p.encode()) == 2420 for p in paths)
    rendered = header
    for key in ["input", "file"]:
        for path in paths:
            rendered += f'\n[[ {key} ]]\npath = "{path}"\nsha256 = "' + "f" * 64 + '"\nbytes = 1\n'
    rendered += "\n"
    assert len(rendered.encode()) == 1294779 > 1048576
    print("submission manifest: exact reference layout 1294779 > 1048576 bytes")


def verify_structural_bound():
    token = "x" * 32
    text = '"' * 129
    def native(cap):
        return dict(head=dict(utf8='"' * cap), len=str(2**64 - 1),
                    truncated=False, sha256="f" * 64)
    file = dict(path=native(128), sha256="f" * 64, bytes=str(2**64 - 1))
    value = dict(target_kind=token, files_pattern=native(1024), mode=token, id=VID,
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
    assert size(value) == 19066
    assert size(value) <= 20 * 1024
    # §3.7.2a: one submit-stage execution, with no tests, reserves two copies.
    assert 2 * (177 * 1024 + 11264) == 385024
    reservation = 2 * (177 * 1024 + 10000 * 11264 + 9997 * 3776)
    assert reservation == 301139840 > 272 * 1024**2
    print("Submission: structural maximum 19066 <= bound 20480")


def verify_preview_contract():
    vectors = json.loads((ROOT.parents[2] / "src/report/wire/fixtures/submission_variants.json").read_bytes())
    for value in [expected(), expected_stage()] + vectors:
        submission = value.get("submission", value)
        assert len(submission["files"]) == min(16, submission["files_count"])
        assert "files_dropped" not in submission
        publication = submission["publication"]
        if publication["kind"] == "not_published":
            assert "message" in publication
            assert publication["message"] is None or isinstance(publication["message"], str)
        for warning in value.get("warnings", []):
            assert isinstance(warning["message"], str)
    assert vectors[0]["publication"]["message"] is None
    assert vectors[1]["publication"]["message"] == "publication failed"
    assert vectors[2]["warnings"][0]["message"] == "clipboard helper failed"
    print("submission variants: first 16 plus total 17, null/text publication, clipboard warning message")


def verify():
    raw = (ROOT / "submit.json").read_bytes()
    value = expected()
    assert json.loads(raw) == value
    assert json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode() == raw
    assert len(json.dumps(value["submission"], separators=(",", ":")).encode()) <= 20 * 1024
    print("submit: canonical source-copy document, native summaries, hashes, bounds")


if __name__ == "__main__":
    verify()
    verify_stage()
    verify_manifest_size()
    verify_structural_bound()
    verify_preview_contract()
