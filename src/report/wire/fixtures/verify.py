"""Independent stdlib oracle for the checked-in JSON and §3.7 arithmetic.

Run with python3 -B src/report/wire/fixtures/verify.py. Rust conformance tests
exercise the real encoders; this oracle can run without compiling the crate.
"""
import base64
import json
import hashlib
import re
import unicodedata
from pathlib import Path
from schema_oracle import schema_version

ROOT = Path(__file__).parent
TOKEN = "x" * 32
U64 = str(2**64 - 1)
U32 = 2**32 - 1
I32 = -(2**31)
HEX = "f" * 64
TEXT = '"' * 129
SCORE = "9" * 14 + "." + "9" * 9


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def unique(pairs):
    value = {}
    for key, member in pairs:
        assert key not in value, key
        value[key] = member
    return value


def native(cap, binary=False):
    head = {"bytes_b64": base64.b64encode(b"\xff" * cap).decode()} if binary else {"utf8": '"' * cap}
    return dict(head=head, len=U64, truncated=True, sha256=HEX)


def cause():
    return dict(kind="capture_loss", stream=TOKEN, loss=TOKEN)


def cls():
    return dict(kind="infrastructure", causes=[cause()] * 8, causes_dropped=U32)


def signal():
    return dict(kind="signal", signal=I32, name=TOKEN, core_dumped=False)


def execution():
    return dict(kind="started", status=dict(kind="exited", code=I32, ntstatus=TOKEN), stop_trigger=dict(kind="output_budget", stream=TOKEN), enforced_at_us=U64, violations=[dict(kind="output_budget", stream=TOKEN, offset=U64)] * 3, cleanup=dict(kind="unverified", reason=TOKEN), kill_attempts=U32)


def stream():
    return dict(observed=U64, stored=U64, forwarded=U64, eof=False, complete=False, exceeded_at=U64, losses=[dict(kind="write_error", os_error=I32)] * 6, file="r99999/out/stdout")


def measurement():
    return dict(kind=TOKEN, value=U64, unit=TOKEN, scope=TOKEN, aggregation=TOKEN, completeness=TOKEN, method="x" * 34, reason=TOKEN, sampling=None)


def sampling():
    return dict(interval_us=U64, samples=U64, incomplete_samples=U64)


def oom_note():
    return dict(kind=TOKEN, count=U64, oom=U64)


def limit():
    return dict(kind=TOKEN, configured=U64, installed=U64, mechanism=TOKEN, effective_soft=U64, effective_hard=U64, swap=TOKEN, outer=dict(kind="known", bytes=U64), normalised=U64, inherited_soft=U64, inherited_hard=U64)


def summary():
    return dict([("class", cls()), ("execution", execution()), ("timing", dict(setup_us=U64, wall_us=U64, observer=TOKEN)), ("deadline_us", U64), ("stdout", stream()), ("stderr", stream()), ("measurements", [dict(measurement(), sampling=sampling())] + [measurement()] * 5), ("limits", [limit()] * 4), ("supervisor_errors", [TOKEN] * 8), ("notes", [oom_note(), dict(kind="pids_limit_hit", count=U64, scope="hierarchical", provisional=False)] + [TOKEN] * 14), ("notes_dropped", U32), ("cwd_overflow_bytes", U64), ("cpu_limit", dict(signal=I32, cpu_us=U64))])


def persist():
    return dict(kind="io", os_error=I32, message=TEXT)


def reference():
    return dict(digest=HEX, path="r99999/record.json", error=persist())


def entry(binary=False):
    return dict([("index", U32), ("stage", TOKEN), ("role", dict(kind="hook", name="x" * 64, trigger=TOKEN)), ("coverage", dict(kind="not_started", reason=dict(kind="create_failed", api=TOKEN, os_error=I32))), ("run", "r99999"), ("program", native(256, binary)), ("spec", reference()), ("record", reference()), ("summary", summary()), ("class", None), ("invariant", TOKEN)])


def check():
    return dict(kind="failed", fail="wrong_answer", reason=TOKEN, diag=dict(reserved="x" * 2033))


def test(class_value, check_value):
    return dict([("id", "x" * 64), ("solution", U32), ("passes", None), ("origin", TOKEN), ("answer", TOKEN), ("input_sha256", HEX), ("answer_sha256", HEX), ("executions", dict(first=U32, count=U32)), ("class", class_value), ("check", check_value), ("diagnostic", False), ("verdict", dict(kind="internal_error", invariant=TOKEN)), ("score", None), ("validation", None), ("judges", []), ("session", None), ("rerun", None), ("check_override", None), ("output_file", None)])


def aggregate():
    return dict(test="x" * 64, iterations=U32, succeeded=U32, wall_us=dict(min=U64, median=U64, max=U64))


def warning(binary=False):
    return dict(kind="recovery", paths=U32, first=native(128, binary), message=TEXT)


def hook():
    return dict(name="x" * 64, trigger=TOKEN, execution=U32, outcome=dict(kind="internal_error", invariant=TOKEN))


def capture(binary=False):
    return dict(check=dict(kind="unchecked", reasons=[TOKEN] * 4), sources=[native(128, binary)] * 16, sources_dropped=U32, support_files=[native(128, binary)] * 16, support_files_dropped=U32, counts=dict(sources=U32, support_files=U32), bytes=U64, lists_sha256=HEX, manifest="inputs/capture.json")


def build(binary=False):
    return dict(execution=U32, build_id="b99999", cache=dict(hit=False, key=HEX, source_job=None), artifact_digest=None, output_root="builds/b99999", result=dict(kind="failed", cause=dict(kind="missing_output", names=[native(128, binary)] * 16, names_dropped=U32)), artifacts=[], artifacts_dropped=0)


def diagnostic(binary=False):
    return dict(file=native(256, binary), key=TEXT, line=U32, col=U32, message=TEXT)


def header(binary=False):
    value = json.loads((ROOT / "passing.json").read_bytes())
    value["persistence"] = dict(report=dict(kind="failed", error=persist()), durability=None)
    value["workspace"] = native(1024, binary)
    value["problem"] = dict(identity="local:" + "x" * 64, name="x" * 64, kind=TEXT, dir="x" * 75)
    compare = dict(kind="float")
    for key in ["abs", "rel", "rel_base", "combine", "ulps", "int_exact", "reserved_a", "reserved_b"]:
        compare[key] = dict(text="x" * 32, bits="f" * 16)
    value["target"] = dict(kind="program", pattern=None, name="x" * 64, language="x" * 64, profile="x" * 64, debug=None, build_free=False, compare=compare, check=dict(kind=TOKEN, answer=TOKEN, scoring=dict(kind=TOKEN, scale=SCORE, aggregation=TOKEN), display=TOKEN, interactive=dict(checking=TOKEN, mode=TOKEN, persistent=False, idle_us=U64, early_reader_close=False, interactor_allowance_us=U64, peer_allowance_us=U64, solution_seed=TOKEN, interactor_seed=TOKEN), run_twice=None), io=None, run_deadline=dict(us=U64, source=TOKEN), published_limits=dict(time_ms=U32, memory_bytes=U64), local_limits=[limit()] * 4)
    value["capture"] = capture(binary)
    value["fingerprints"] = dict(source=HEX, tests=HEX, judge=HEX)
    value["build"] = build(binary)
    role = json.loads((ROOT / "role_size_vectors.json").read_bytes())[2 if binary else 0]
    value["roles"] = [dict(role, role=name) for name in ["checker", "validator", "interactor"]]
    for key in ["executions", "tests", "aggregates"]:
        value[key] = []
    result = value["result"]
    result["verdict"] = result["primary_verdict"] = TOKEN
    result["partial"] = False
    result["cancellation"] = dict(requested_at_us=U64, source=TOKEN, phase=TOKEN)
    result["pre_delivery_exit"] = dict(code=I32, reraise=TOKEN)
    def fill(value):
        return {key: fill(member) for key, member in value.items()} if isinstance(value, dict) else U32
    result["counts"] = fill(result["counts"])
    result["internal"] = dict(invariant=TOKEN, locus=dict(kind="test", test="x" * 64), message=TEXT)
    result["score"] = dict(kind=TOKEN, aggregation=TOKEN, value=SCORE, max=SCORE, full=False)
    value["fact"] = dict(outcome=dict(kind="not_published", reason=TOKEN, message=TEXT), warnings=[TOKEN] * 2)
    value["hooks"] = [hook()] * 32
    value["hooks_dropped"] = U32
    value["warnings"] = [warning(binary)] * 24
    value["warnings_dropped"] = U32
    value["cpf_version"] = TOKEN
    value["command"] = TOKEN
    value["events"] = dict(dropped=U64)
    value["timing"] = dict(started_at="9999-12-31T23:59:59.999Z", finished_at="9999-12-31T23:59:59.999Z", duration_us=U64)
    return value


def decimal(value):
    assert isinstance(value, str) and re.fullmatch(r"0|[1-9][0-9]*", value)
    assert int(value) <= 2**64 - 1
    return int(value)


def i32(value):
    assert type(value) is int and -(2**31) <= value < 2**31


def portable_name(name):
    assert isinstance(name, str) and 1 <= len(name.encode()) <= 255
    assert name not in [".", ".."] and not name.endswith((".", " "))
    assert not any(c in '/\\:<>"|?*' or ord(c) < 32 or ord(c) == 127 for c in name)
    assert not name[:5].lower() == ".cpf-"
    stem = name.split(".")[0].rstrip(" ").upper()
    assert stem not in {"CON", "PRN", "AUX", "NUL"}
    assert name.upper() not in {"CONIN$", "CONOUT$"}
    assert not (stem[:3] in {"COM", "LPT"} and stem[3:] in set("123456789¹²³"))


def file_io_config(value):
    assert list(value) == ["input", "output", "stdin"]
    assert value["input"] is not None or value["output"] is not None
    for name in [value["input"], value["output"]]:
        if name is not None:
            portable_name(name)
    assert value["stdin"] == ("null_device" if value["input"] is not None else "test_input")
    if value["input"] is not None and value["output"] is not None:
        def key(name):
            return unicodedata.normalize("NFD", unicodedata.normalize("NFD", name).casefold())
        assert key(value["input"]) != key(value["output"])


REJECTIONS = dict(missing="output_missing", misnamed="output_misnamed",
                  not_regular="output_not_regular", unreadable="output_unreadable",
                  too_large="output_too_large", too_many_entries="output_dir_too_large")


def output_file(value):
    kind = value["kind"]
    members = {
        "collected": ["bytes", "sha256", "path"], "not_regular": ["type"],
        "unreadable": ["os_error"], "too_large": ["bytes", "budget"],
        "not_collected": ["reason", "os_error"], "missing": [], "misnamed": [],
        "too_many_entries": [], "not_attempted": [],
    }
    assert kind in members and list(value) == ["source", "kind"] + members[kind] and value["source"] == "collected"
    if kind == "collected":
        decimal(value["bytes"])
        assert re.fullmatch("[0-9a-f]{64}", value["sha256"])
        assert re.fullmatch(r"r[0-9]{5}/out/output", value["path"])
    elif kind == "not_regular":
        assert value["type"] in ["link", "directory", "other"]
    elif kind == "unreadable":
        i32(value["os_error"])
    elif kind == "too_large":
        assert decimal(value["bytes"]) > decimal(value["budget"])
    elif kind == "not_collected":
        assert value["reason"] in ["io", "timeout", "unstable"]
        if value["os_error"] is not None:
            assert value["reason"] == "io"
            i32(value["os_error"])


def budget_streams(value, is_test):
    assert list(value) == ["kind", "stream", "streams"] and value["kind"] == "output_budget"
    streams = value["streams"]
    order = ["stdout", "stderr"] + (["output_file"] if is_test else [])
    assert streams and streams == [s for s in order if s in streams]
    assert value["stream"] == streams[0]


def shaped_bound(planned, tests, aggregates, validator=False, judges=0, interactive=False, output=False, persistent=False):
    assert 0 <= planned <= 10_000 and 0 <= tests <= 10_000 and 0 <= aggregates <= planned
    assert 0 <= judges <= 2 and not (interactive and output)
    assert not persistent or interactive
    if validator or judges or interactive:
        assert tests <= 1000
    per_test = 3584 + validator * 2560 + judges * 11264 + interactive * 19456 + persistent * 512 + output * 192
    return 163840 + planned * 11264 + per_test * tests + aggregates * 256


def verify_file_io():
    def fixture(name):
        return json.loads((ROOT / name).read_bytes(), object_pairs_hook=unique)
    configs = fixture("file_io_configs.json")
    for config in configs:
        file_io_config(config)
    outputs = fixture("file_io_variants.json")
    for output in outputs:
        output_file(output)
        assert len(encode(output)) + 15 <= 190
    checks = fixture("file_io_checks.json")
    for check_value in checks:
        assert list(check_value) == ["kind", "reason"] and check_value["kind"] == "output_rejected"
        assert check_value["reason"] in REJECTIONS.values()
    assert {v["reason"] for v in checks} == set(REJECTIONS.values())
    warnings = fixture("file_io_warnings.json")
    for warning in warnings:
        assert list(warning) == ["kind", "run", "detail", "message"]
        assert warning["kind"] == "io_scratch" and re.fullmatch(r"r[0-9]{5}", warning["run"])
        assert warning["detail"] in ["staged_input_kept", "output_kept", "partial_copy_kept", "not_measured"]
        assert len(encode(warning["message"])) == 260
        assert len(encode(warning)) <= 351
    report = fixture("file_io_report.json")
    assert list(report["target"]) == ["kind", "pattern", "name", "language", "profile", "debug", "judge_limits", "build_free", "compare", "check", "io", "run_deadline", "published_limits", "local_limits"]
    file_io_config(report["target"]["io"])
    output_file(report["tests"][0]["output_file"])
    assert list(report["tests"][0])[-1] == "output_file"
    for execution in report["executions"]:
        assert execution["summary"]["class"] == {"kind": "exited_zero"}
    assert len(encode(report)) <= shaped_bound(1, 1, 0, output=True)
    vectors = fixture("file_io_size_vectors.json")
    assert vectors["io"] == configs[2]
    test_value = test(signal(), check())
    test_value["check"]["diag"] = dict(reserved='"' * 1016 + "x")
    assert len(encode(test_value["check"]["diag"])) == 2048
    test_value["output_file"] = outputs[0]
    assert vectors["test"] == test_value
    budget_streams(vectors["class"], True)
    assert vectors["class"]["streams"] == ["stdout", "stderr", "output_file"]
    for name, value, bound in [("target.io (member)", vectors["io"], 562),
                               ("output_file (member)", outputs[0], 190),
                               ("test class (3 streams)", vectors["class"], 204),
                               ("test entry with output file", test_value, 3776)]:
        size = len(encode(value)) + (6 if name.startswith("target") else 15 if name.startswith("output_file") else 0)
        assert size <= bound
        print(f"file I/O {name}: {size} <= bound {bound}")
    for binary in [False, True]:
        head = header(binary)
        head["target"]["io"] = vectors["io"]
        actual = len(encode(head)) + 10_000 * sum(len(encode(v)) for v in [entry(binary), test_value, aggregate()]) + 3 * 9999
        bound = shaped_bound(10_000, 10_000, 10_000, output=True)
        assert actual <= bound == 153_123_840
        assert 2 * bound == 306_247_680 > 272 * 1024**2
        print(f"file I/O {'base64' if binary else 'utf8'} 10000 full entries: {actual} <= bound {bound}; reservation {2 * bound}")
    assert 2 * shaped_bound(8373, 1000, 0, validator=True, judges=2, interactive=True) == 285_210_624
    assert 2 * shaped_bound(8374, 1000, 0, validator=True, judges=2, interactive=True) > 272 * 1024**2
    assert shaped_bound(4004, 1000, 0, validator=True, judges=2, interactive=True, persistent=True) == 93_904_896
    assert 2 * shaped_bound(8327, 1000, 0, validator=True, judges=2, interactive=True, persistent=True) == 285_198_336
    assert 2 * shaped_bound(8328, 1000, 0, validator=True, judges=2, interactive=True, persistent=True) > 272 * 1024**2


def score(value):
    assert isinstance(value, str) and re.fullmatch(r"(0|[1-9][0-9]{0,13})(\.[0-9]{0,8}[1-9])?", value)
    whole, _, fraction = value.partition(".")
    return int(whole) * 10**9 + int((fraction + "0" * 9)[:9])


def verify_judging():
    def fixture(name):
        return json.loads((ROOT / name).read_bytes(), object_pairs_hook=unique)
    def summary(value, cap):
        assert list(value) == ["head", "len", "truncated", "sha256"]
        head = value["head"]
        data = head["utf8"].encode() if "utf8" in head else base64.b64decode(head["bytes_b64"], validate=True)
        assert len(data) <= cap and decimal(value["len"]) >= len(data)
        assert value["truncated"] == (decimal(value["len"]) > len(data))
        if not value["truncated"]:
            assert value["sha256"] == hashlib.sha256(data).hexdigest()
    configs = fixture("batch_check_configs.json")
    assert [c["display"] for c in configs] == ["cpf", "judge_cf", "judge_cf"]
    for config in configs:
        assert list(config) == ["kind", "answer", "scoring", "display", "interactive", "run_twice"]
        assert config["interactive"] is None
    checks = fixture("batch_checks.json")
    for check_value in checks:
        members = dict(rejected=["fail", "role"], scored=["raw", "scale", "role"], judge_failed=["class", "role", "reason"], unchecked=["reason"])
        assert list(check_value) == ["kind"] + members[check_value["kind"]]
    assert checks[-2:] == [dict(kind="unchecked", reason=r) for r in ["checking_unverified", "checking_interrupted"]]
    judges = fixture("batch_judges.json")
    for judge in judges:
        assert list(judge) == ["role", "name", "execution", "profile", "result", "message", "stderr", "report"]
        assert judge["role"] in ["checker", "validator", "interactor"]
        assert judge["profile"] in ["simple", "testlib"]
        if judge["message"] is not None:
            summary(judge["message"], 4096)
        if judge["stderr"] is not None:
            summary(judge["stderr"], 1024)
        result = judge["result"]
        if result is not None:
            members = dict(passed=[], rejected=["fail"], scored=["raw", "scale"], judge_failed=["class", "reason"], unverified=[], not_read=["reason"])
            assert list(result) == ["kind"] + members[result["kind"]]
            if result["kind"] == "scored":
                assert score(result["raw"]) <= score(result["scale"])
        report = judge["report"]
        if report is not None:
            assert list(report) == ["path", "bytes", "encoding"]
            assert re.fullmatch(r"r[0-9]{5}/judge/report", report["path"])
            assert decimal(report["bytes"]) <= 65537
            assert report["encoding"] in ["utf_8", "windows_1251", None]
        assert len(encode(judge)) <= 11264
    validations = fixture("batch_validation.json")
    assert [v["outcome"] for v in validations] == ["valid", "invalid", "validation_failed", "validator_failed", "not_run"]
    for value in validations:
        assert list(value) == ["execution", "profile", "outcome", "stderr"]
        assert len(encode(value)) <= 2560
    scores = fixture("batch_scores.json")
    assert scores == [dict(kind="points", aggregation="sum", value="12.5", max="100", full=False, selection=None, groups=None), dict(kind="incomplete", aggregation="min", missing=1, selection=None, groups=None), dict(kind="no_tests", selection=None, groups=None)]
    report = fixture("batch_scored_report.json")
    assert report["result"]["score"] == scores[0]
    assert report["tests"][0]["score"] == "12.5"
    assert report["tests"][0]["judges"] == [judges[4]]
    assert report["tests"][0]["check"] == dict(kind="scored", raw="12.5", scale="100", role="checker")
    # Both caps are full simultaneously; quotes and backslashes force 2x escaping,
    # NUL forces base64. Every other member takes its longest value.
    classes = ["declared_fail", "protocol_unsupported", "report_invalid", "artefact_invalid", "crashed", "test_data_error"]
    reasons = ["declared_fail", "exit_unsupported", "outcome_unsupported", "points_not_enabled", "outside_authority", "report_missing", "report_not_regular", "report_unreadable", "report_too_large", "report_undecodable", "report_malformed", "report_schema", "points_invalid", "disagreement", "tout_missing", "tout_not_regular", "tout_unreadable", "tout_too_large", "signal", "exit_code", "wall_deadline", "output_budget", "memory_limit", "cpu_time_limit", "dialogue_output", "peer_allowance_expired", "invalid_input", "validation_failed"]
    longest = lambda values: max(values, key=len)
    vectors = fixture("batch_size_vectors.json")
    assert len(vectors) == 6
    for index, char in enumerate(['"', "\\", "\0"]):
        def full_text(n):
            data = char.encode() * n
            head = dict(bytes_b64=base64.b64encode(data).decode()) if char == "\0" else dict(utf8=data.decode())
            return dict(head=head, len=U64, truncated=True, sha256=HEX)
        evidence = dict(role=longest(["checker", "validator", "interactor"]), name=None, execution=U32, profile=longest(["testlib", "simple"]), result=dict(kind="judge_failed", **{"class": longest(classes)}, reason=longest(reasons)), message=full_text(4096), stderr=full_text(1024), report=dict(path="r99999/judge/report", bytes="65536", encoding="windows_1251"))
        validation = dict(execution=U32, profile="testlib", outcome=longest(["valid", "invalid", "validation_failed", "validator_failed", "not_run"]), stderr=full_text(1024))
        assert [list(v) for v in vectors[2 * index:2 * index + 2]] == [list(evidence), list(validation)]
        assert [evidence, validation] == vectors[2 * index:2 * index + 2]
        assert len(encode(evidence)) <= 10928 and len(encode(validation)) <= 2321
        test_value = test(signal(), check())
        test_value.update(validation=validation, judges=[evidence])
        assert len(encode(test_value)) <= 3584 + 2560 + 11264
    assert fixture("judge_cf_display.json") == ["PE  presentation error", "WA  presentation error"]
    print("batch judging: result/validation/score vectors; full 4 KiB message + 1 KiB diagnostic fit T")


REPORT_MEMBERS = ["schema", "document", "platform", "outcome", "cpf_version", "command", "job", "workspace", "problem", "target", "capture", "fingerprints", "build", "roles", "executions", "sessions", "tests", "aggregates", "result", "fact", "submission", "hooks", "hooks_dropped", "warnings", "warnings_dropped", "events", "timing", "refusal", "stress", "replay"]
TEST_MEMBERS = ["id", "solution", "passes", "origin", "answer", "input_sha256", "answer_sha256", "executions", "class", "check", "diagnostic", "verdict", "score", "validation", "judges", "session", "rerun", "check_override", "output_file"]
BY_VERDICT = ["passed", "output_rejected", "wrong_answer", "unchecked", "checker_failed", "wall_deadline", "output_budget", "memory_limit", "cpu_time_limit", "signal", "nonzero_exit", "cancelled", "infrastructure", "not_run", "internal_error", "presentation_error", "scored", "session_limit", "idle"]


def verify_roles():
    def fixture(name):
        return json.loads((ROOT / name).read_bytes(), object_pairs_hook=unique)
    def preview(v):
        assert list(v) == ["head", "len", "truncated", "sha256"]
        assert list(v["head"]) in [["utf8"], ["bytes_b64"]]
        if "utf8" in v["head"]:
            data = v["head"]["utf8"].encode()
            assert not any(ord(c) < 32 or ord(c) == 127 for c in v["head"]["utf8"])
        else:
            data = base64.b64decode(v["head"]["bytes_b64"], validate=True)
            assert base64.b64encode(data).decode() == v["head"]["bytes_b64"]
        assert len(data) <= 128 and decimal(v["len"]) >= len(data)
        assert v["truncated"] == (decimal(v["len"]) > len(data))
        assert re.fullmatch("[0-9a-f]{64}", v["sha256"])
        if not v["truncated"]:
            assert hashlib.sha256(data).hexdigest() == v["sha256"]
    def role(v):
        assert list(v) == ["role", "name", "profile", "origin", "build", "capture", "provenance"]
        assert v["role"] in ["checker", "validator", "interactor", "generator", "brute"]
        assert (v["profile"] is not None) == (v["role"] not in ["generator", "brute"])
        origin = v["origin"]
        assert list(origin) == (["kind", "language", "entry"] if origin["kind"] == "built" else ["kind", "program"])
        for key in ["entry", "program"]:
            if origin.get(key) is not None:
                preview(origin[key])
        c = v["capture"]
        assert list(c) == ["check", "sources", "sources_dropped", "support_files", "support_files_dropped", "counts", "bytes", "lists_sha256", "content_sha256"]
        assert c["check"] in [dict(kind="checked"), dict(kind="unchecked", reasons=["shell_stage"])]
        for key in ["sources", "support_files"]:
            assert len(c[key]) <= 16 and c["counts"][key] == len(c[key]) + c[key + "_dropped"]
            for value in c[key]:
                preview(value)
        decimal(c["bytes"])
        for key in ["lists_sha256", "content_sha256"]:
            assert re.fullmatch("[0-9a-f]{64}", c[key])
        p = v["provenance"]
        if origin["kind"] == "prebuilt":
            assert p == dict(kind="declared") and v["build"] is None
        else:
            assert list(p) == ["kind", "header"] and p["kind"] == "built"
            h = p["header"]
            if h["kind"] == "candidate":
                assert list(h) == ["kind", "path", "sha256", "pinned"]
                preview(h["path"])
                assert type(h["pinned"]) is bool and re.fullmatch("[0-9a-f]{64}", h["sha256"])
            elif h["kind"] == "not_identified":
                assert list(h) == ["kind", "reason"] and h["reason"] in ["none", "ambiguous", "not_beside_sources", "angle_include"]
            else:
                assert h == dict(kind="not_applicable")
            assert (h["kind"] != "not_applicable") == (v["profile"] == "testlib")
        build_value = v["build"]
        if build_value is not None:
            assert list(build_value) == ["execution", "build_id", "cache", "artifact_digest", "output_root", "result", "artifacts", "artifacts_dropped"]
            assert build_value["output_root"] == "builds/" + build_value["build_id"]
            for a in build_value["artifacts"]:
                preview(a)
            if build_value["result"]["kind"] == "failed":
                assert build_value["artifacts"] == [] and build_value["artifacts_dropped"] == 0
                for name in build_value["result"]["cause"].get("names", []):
                    preview(name)
            assert len(encode(build_value)) <= 7176
        assert len(encode(v)) <= 22040
    provenance = fixture("role_provenance.json")
    assert [v["provenance"]["header"].get("reason", v["provenance"]["header"].get("pinned")) for v in provenance] == [True, False, "ambiguous", "not_beside_sources", "none", "angle_include"]
    vectors = fixture("role_size_vectors.json")
    for v in provenance + vectors:
        role(v)
    for v, char in zip(vectors, ['"', "\\", "\0"]):
        head = v["capture"]["sources"][0]["head"]
        data = head["utf8"].encode() if "utf8" in head else base64.b64decode(head["bytes_b64"])
        assert data == char.encode() * 128 and len(v["capture"]["sources"]) == 16
        assert len(v["capture"]["support_files"]) == 16
    warnings = fixture("judging_warnings.json")
    assert [v["detail"] for v in warnings] == ["staged_copy_kept", "transcript_kept", "not_identified", "not_pinned", "declared"]
    for v in warnings:
        assert list(v) == (["kind", "run", "detail", "message"] if v["kind"] == "judge_scratch" else ["kind", "role", "detail", "message"])
        assert len(encode(v["message"])) == 260 and len(encode(v)) <= 768
    configs = fixture("interactive_configs.json")
    assert len(configs) == 6
    for config in configs:
        assert list(config) == ["kind", "answer", "scoring", "display", "interactive", "run_twice"] and config["kind"] == "interactive"
        i = config["interactive"]
        assert list(i) == ["checking", "mode", "persistent", "idle_us", "early_reader_close", "interactor_allowance_us", "peer_allowance_us", "solution_seed", "interactor_seed"]
        assert i["checking"] in ["interactor", "checker", "interactor_checker"] and i["mode"] in ["relay", "direct"]
        for key in ["idle_us", "interactor_allowance_us", "peer_allowance_us"]:
            if i[key] is not None:
                decimal(i[key])
        assert i["solution_seed"] == "env" and i["interactor_seed"] == "argv"
        assert len(encode(config)) <= 630
    events = fixture("judging_run_events.json")
    assert [e["stage"] for e in events] == ["build", "checker", "validator", "interactor"]
    for event in events:
        assert list(event) == ["event", "seq", "run", "execution", "stage", "role", "digest"]
        assert event["event"] == "run_started" and re.fullmatch("r[0-9]{5}", event["run"])
        decimal(event["seq"])
        assert re.fullmatch("[0-9a-f]{64}", event["digest"]) and len(encode(event)) < 400
        # A role build has stage build; each judge role has its own stage.
        expected = dict(role_build="build").get(event["role"]["kind"], event["role"]["kind"])
        assert event["stage"] == expected
    print("roles: provenance, builds, capture lists, warnings, interactive configuration and run events fit their bounds")


IRID = "18446744073709551615.candidate_interactor"
FID = "f-" + "f" * 32 + "-" + U64 + "-" + U64
BATCH_ROLES = ["generator", "validator", "brute", "candidate", "checker"]


def stress_member(binary=False):
    """Report §4.14 at the §3.7.1 maxima (R-S04): 8 runs per ref, 8 causes."""
    diag = dict(iteration=U64, seed=U64, role=TOKEN, reason=TOKEN, source=TOKEN, text=native(1024, binary))
    aggregate = dict([("class", TOKEN), ("count", U64), ("first", dict(iteration=U64, seed=U64)), ("diagnostics", [diag] * 16), ("diagnostics_dropped", U32)])
    run = dict([("role", TOKEN), ("class", cls()), ("record", dict(digest=HEX, path="x" * 64, error=persist()))])
    saved = dict(kind="not_promoted", reason=TOKEN, path="x" * 85, message=TEXT)
    ref = dict([("id", FID), ("iteration", U64), ("seed", U64), ("class", TOKEN), ("role", TOKEN), ("reason", TOKEN), ("saved", saved), ("runs", [run] * 8)])
    timing = dict(role=TOKEN, runs=U64, wall_us=dict(min=U64, max=U64, total=U64))
    member = dict([("mode", TOKEN), ("shape", TOKEN), ("seeds", dict(start=U64, last=U64)), ("budget", dict(iterations=U64, time_us=U64)), ("stop", dict(reason=TOKEN, iteration=U64)), ("iterations", dict(admitted=U64, retired=U64, saved=U32, promoted=U32, not_saved=U64)), ("runs", U64), ("captured_bytes", U64), ("binaries_bytes", U64), ("classes", [aggregate] * 8), ("failures", [ref] * 20), ("failures_dropped", U64), ("timing", [timing] * 8), ("replay", dict(of=FID, requested=FID, resolved=FID, original_class=TOKEN, reproduced=False, from_input=False, binaries=False)), ("cleanup_failed", dict(paths=[native(256, binary)] * 16, paths_dropped=U32))])
    return member, [("StressDiag", diag, 2401, 2401), ("class aggregate", aggregate, 38631, 38631), ("failure run", run, 1681, 1681), ("failure ref", ref, 14186, 14186), ("stress member", member, 605845, 606208)]


def verify_two_pass_stress_bounds():
    roles = ["generator", "validator", "brute_run1", "brute_bridge", "brute_run2", "brute_checker", "candidate_run1", "candidate_bridge", "candidate_run2", "candidate_checker"]
    for binary in [False, True]:
        member, _ = stress_member(binary)
        member["shape"] = "run_twice"
        member["effective_judge"] = dict(kind="checker", overrides_ignored=True, groups_applicable=False)
        row = member["failures"][0]["runs"][0]
        runs = [dict(row, role=role, **{"pass": 1 if role.endswith("run1") else 2 if role.endswith("run2") else None}) for role in roles]
        member["failures"] = [dict(ref, runs=runs) for ref in member["failures"]]
        member["timing"] = [dict(member["timing"][0], role=role) for role in roles]
        assert len(encode(member)) <= 704 * 1024
        head = header(binary)
        head["command"] = "stress"
        head["executions"] = [entry(binary)] * 6
        head["stress"] = member
        assert len(encode(head)) + 24 * (756 - 741) < 2097152
    print("two-pass stress: ten run records, nullable pass and timings fit 704 KiB; full report fits B_S 2 MiB")


def verify_shrinking():
    def doubling(minimum, maximum):
        sizes = []
        size = minimum
        while size < maximum:
            sizes.append(size)
            next_size = min(maximum - 1, size * 2)
            if next_size <= size:
                break
            size = next_size
        return sizes

    assert doubling(100, 100) == []
    assert doubling(3, 100) == [3, 6, 12, 24, 48, 96, 99]
    assert doubling(99, 100) == [99]
    maximum = 2**63 - 1
    assert doubling(maximum // 2, maximum) == [maximum // 2, maximum - 1]
    sizes = doubling(1, maximum)
    assert sizes[-1] == maximum - 1
    assert all(a < b < maximum for a, b in zip(sizes, sizes[1:]))
    refinement = sorted({48 + i * (96 - 48) // 9 for i in range(1, 9)})
    assert refinement == [53, 58, 64, 69, 74, 80, 85, 90]
    assert 5 * 9 + 2 + 2 * 9 + 3 == 68

    original = dict(seed=U64, size=str(maximum), bytes=U64)
    best = dict(seed=U64, size=str(maximum - 1), bytes=U64)
    shrink = dict(attempts=1000, budget=dict(attempts=1000, time_us=U64, extra_seeds=64),
                  **{"from": original, "to": best}, stop="admission_closed", elapsed_us=U64,
                  original=FID, saved=None, best_attempt=999, summaries="shrink/",
                  publication=dict(kind="not_promoted", reason="io",
                                   path="failures/" + FID + "-s", message=TEXT))
    assert len(encode(shrink)) <= 2048
    committed = dict(shrink, saved=FID + "-s", publication=dict(kind="promoted",
                     path="problems/" + "p" * 64 + "/stress/failures/" + FID + "-s", binaries="partial"))
    assert len(encode(committed)) <= 2048
    assert len(encode(FID + "-s")) == 80
    roles = ["generator", "validator", "brute_run1", "brute_bridge", "brute_run2", "brute_checker",
             "candidate_run1", "candidate_bridge", "candidate_run2", "candidate_checker"]
    runs = [dict(role=role, **{"class": "nonzero_exit" if role == "candidate_checker" else "exited_zero"},
                 record=dict(digest=None, path=f"shrink/999.{role}/record.json", error=None)) for role in roles]
    attempt = dict(schema=1, attempt=999, seed=U64, size=str(maximum - 1),
                   seeds=dict(generator=U64, interactor=None, solution=None),
                   **{"class": "candidate_failure"}, candidate_verdict="wrong_answer",
                   predicate=True, input_bytes=U64, runs=runs)
    assert len(encode(attempt)) <= 16 * 1024
    assert 1000 * 16 * 1024 == 16384000
    for binary in [False, True]:
        member, _ = stress_member(binary)
        member["shrink"] = shrink
        head = header(binary)
        head["command"] = "stress"
        head["executions"] = [entry(binary)] * 6
        head["stress"] = member
        assert len(encode(head)) + 24 * (756 - 741) < 2097152
    started = dict(event="shrink_run_started", seq=U64, phase="shrink", attempt=999,
                   run="999.candidate_run2", stage="run", role="candidate_run2", **{"pass": 2}, digest=HEX)
    finished = dict(event="shrink_run_finished", seq=U64, phase="shrink", attempt=999,
                    run="999.candidate_run2", role="candidate_run2", stage="run", **{"pass": 2}, summary=summary())
    assert len(encode(started)) <= 9 * 1024
    assert len(encode(finished)) <= 9 * 1024
    print("shrinking: exact schedules, 68 attempts, upper-bound arithmetic, summary/report/event bounds")


def verify_stress():
    """Report §§3.2, 3.7, 4.14, 7.3 for stress jobs, and the event fixtures."""
    assert len(encode(IRID)) == 43 and len(encode(FID)) == 78
    assert re.fullmatch(r"f-[0-9a-f]{32}-(0|[1-9][0-9]*)-(0|[1-9][0-9]*)", FID) and len(FID) <= 76
    for binary in [False, True]:
        member, rows = stress_member(binary)
        iteration_files = dict(summary())
        for key in ["stdout", "stderr"]:
            iteration_files[key] = dict(stream(), file="iterations/" + IRID + "/out/" + key)
        rows += [("iteration_run_finished event", dict(event="iteration_run_finished", seq=U64, run=IRID, summary=summary()), 8873, 9216),
                 # The capture `file` of an iteration run is job-relative under
                 # `iterations/` (64 bytes at most); still one 7 KiB event line.
                 ("iteration_run_finished, iteration capture files", dict(event="iteration_run_finished", seq=U64, run=IRID, summary=iteration_files), 9216, 9216),
                 ("output_chunk event with irid", dict(event="output_chunk", seq=U64, run=IRID, stream=TOKEN, bytes=dict(bytes_b64=base64.b64encode(b"\xff" * 4096).decode())), 5656, 8192),
                 ("iteration_started event", dict(event="iteration_started", seq=U64, iteration=U64, seed=U64, seeds=dict(interactor=U64, solution=U64)), 400, 400),
                 ("iteration_run_started event", dict(event="iteration_run_started", seq=U64, run=IRID, stage=TOKEN, role=TOKEN, digest=HEX), 400, 400),
                 ("iteration_finished event", dict(event="iteration_finished", seq=U64, iteration=U64, **{"class": TOKEN}, role=TOKEN, reason=TOKEN, saved=FID), 400, 400)]
        for name, value, total, bound in rows:
            actual = len(encode(value))
            assert actual <= total and actual <= bound, (name, binary, actual, total, bound)
            print(f"{'base64' if binary else 'utf8'} {name}: {actual} <= table {total} <= bound {bound}")
        # §3.7.2 B_S: the judging header with two further role entries, `irid`
        # warnings (+15 B each), six maximal builds and the stress member.
        head = header(binary)
        role = json.loads((ROOT / "role_size_vectors.json").read_bytes())[2 if binary else 0]
        head["roles"] = [dict(role, role=name) for name in ["checker", "validator", "interactor", "generator", "brute"]]
        head["command"] = "stress"
        stress_header = len(encode(head)) + 24 * (756 - 741)
        assert stress_header <= 163518 <= 167936, stress_header
        head["executions"] = [entry(binary)] * 6
        head["stress"] = member
        report = len(encode(head)) + 24 * (756 - 741)
        assert report <= 832193 <= 2097152, report
        print(f"{'base64' if binary else 'utf8'} stress report: header {stress_header} <= 167936, report {report} <= B_S 2097152")
    assert 167936 + 6 * (11264 + 1) + 605845 + 10 == 841381
    # §3.7.2a replaces B_S with 2 MiB (4 MiB reserved).
    assert 167936 + 6 * (11264 + 1) + 704 * 1024 + 32768 + 2048 < 2097152
    assert 2 * 2097152 == 4194304
    events = json.loads((ROOT / "iteration_events.json").read_bytes(), object_pairs_hook=unique)
    order = dict(iteration_started=["event", "seq", "iteration", "seed", "seeds"],
                 iteration_run_started=["event", "seq", "run", "stage", "role", "digest"],
                 output_chunk=["event", "seq", "run", "phase", "attempt", "stream", "bytes"],
                 iteration_run_finished=["event", "seq", "run", "summary"],
                 iteration_finished=["event", "seq", "iteration", "class", "role", "reason", "saved"])
    irid = re.compile(r"(0|[1-9][0-9]{0,19})\.(" + "|".join(BATCH_ROLES) + ")")
    for event in events:
        assert list(event) == order[event["event"]], event["event"]
        decimal(event["seq"])
        assert "execution" not in event and not str(event.get("run", "")).startswith("r")
        if "run" in event:
            assert irid.fullmatch(event["run"]) and int(event["run"].split(".")[0]) <= 2**64 - 1
        if event["event"] == "iteration_run_started":
            assert event["role"] == event["run"].split(".")[1]
            assert event["stage"] in ["generator", "brute", "run", "checker", "validator", "interactor"]
        if event["event"] == "iteration_finished":
            assert event["saved"] is None or re.fullmatch(r"f-[0-9a-f]{32}-(0|[1-9][0-9]*)-(0|[1-9][0-9]*)", event["saved"])
            assert (event["role"] == "none") == (event["class"] == "passed")
    # R-S09: warnings use the disjoint iteration grammar, with the same cap.
    warnings = json.loads((ROOT / "iteration_warnings.json").read_bytes(), object_pairs_hook=unique)
    assert [w["kind"] for w in warnings] == ["retention", "judge_scratch", "persist", "persist"]
    warning_order = dict(retention=["kind", "detail", "run", "bytes", "message"],
                         judge_scratch=["kind", "run", "detail", "message"],
                         persist=["kind", "artefact", "run", "error", "message"])
    warning_irid = re.compile(r"(0|[1-9][0-9]{0,19})\.(generator|validator|brute|candidate|checker|brute_interactor|brute_checker|candidate_interactor|candidate_checker)")
    for w in warnings:
        assert list(w) == warning_order[w["kind"]]
        assert w["kind"] != "persist" or w["artefact"] in ("spec", "record", "cleanup_log")
        assert warning_irid.fullmatch(w["run"]) and int(w["run"].split(".")[0]) <= 2**64 - 1
        assert len(encode(w)) <= 756 <= 768
    # R-S08: one job_started, seventeen attempts per five-run iteration with
    # output. A stalled consumer's delivered sequence plus gaps is the attempt
    # count, independently of how the scheduler interleaves its later drain.
    attempts = 1 + 10005 * 17
    capacity = (8 * 1024 * 1024) // (9 * 1024)
    delivered = list(range(capacity)) + list(range(1 + 10003 * 17, attempts))
    gaps = delivered[0] + sum(b - a - 1 for a, b in zip(delivered, delivered[1:])) + attempts - delivered[-1] - 1
    assert gaps > 0 and len(delivered) + gaps == attempts
    # R-S07: the maximum final composition, including stress result lines,
    # remains inside the lossless stderr allowance even with progress stalled.
    assert (64 + 29 + 16 + 128) * 512 == 121344 <= 163840
    print("stress: irid/fid widths, stress member and B_S, iteration event order and identities")


def rerun_read(test):
    rerun = test["rerun"]
    if rerun is None:
        return
    assert re.fullmatch(r"[0-9]{17}-[0-9a-f]{16}", rerun["of_job"])
    assert type(rerun["of_index"]) is int and 0 <= rerun["of_index"] <= 2**32 - 1
    assert re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]{0,63}", rerun["of_test"])
    assert ".." not in rerun["of_test"]
    portable_name(rerun["of_test"])
    assert rerun["of_test"] == test["id"]
    assert rerun["reproduced"] is None or type(rerun["reproduced"]) is bool
    assert (rerun["reproduced"] is None) == (test["session"] is None)
    assert len(encode(rerun)) + (len(encode(test["session"])) if test["session"] else 0) <= 19456


def job_report_members(report, path):
    """Appendix A order with every always-present member (report §3.6)."""
    members = list(report)
    expected = REPORT_MEMBERS if report["schema"] >= 2 else [k for k in REPORT_MEMBERS if k != "sessions"]
    assert members in [expected, expected + ["persistence"]], path
    if report["target"] is not None:
        fields = ["kind", "pattern", "name", "language", "profile", "debug", "judge_limits", "build_free", "compare", "check", "io", "run_deadline", "published_limits", "local_limits"]
        if report["schema"] < 3: fields.remove("debug")
        if report["schema"] < 4: fields.remove("judge_limits")
        assert list(report["target"]) == fields, path
    if report["fingerprints"] is not None:
        assert list(report["fingerprints"]) == ["source", "tests", "judge"], path
    if any(t["rerun"] is not None for t in report["tests"]):
        assert report["command"] == "test" and report["fact"] is None
        assert all(t["rerun"] is not None for t in report["tests"])
        assert report["hooks"] == [] and report["hooks_dropped"] == 0
    for value in report["tests"]:
        assert list(value) == (["over_judge"] + TEST_MEMBERS if report["schema"] >= 4 else TEST_MEMBERS), path
        interactive = report.get("target", {}).get("check") if report.get("target") else None
        interactive = interactive.get("interactive") if interactive else None
        first, count = value["executions"]["first"], value["executions"]["count"]
        pair = [e for e in report["executions"] if first <= e["index"] < first + count and e["stage"] in ["run", "interactor"]]
        pair_skipped = len(pair) == 2 and all(e["coverage"]["kind"] == "skipped" for e in pair)
        assert (value["session"] is not None) == (interactive is not None) or (interactive is not None and pair_skipped), path
        if interactive is not None:
            assert value["check"] is None and value["diagnostic"] is False
        rerun_read(value)
        if value["session"] is not None:
            session_read(value["session"])
            assert all(value["session"][k] == interactive[k] for k in ["checking", "mode"])
    assert list(report["result"])[-1] == "score", path
    assert list(report["result"]["counts"]["by_verdict"]) == BY_VERDICT, path


def verify_snapshot(value, archived):
    if not archived:
        assert value is None
        return
    assert list(value) == ["id", "kind", "root", "path", "complete"]
    assert value["kind"] in ["problem", "contest"]
    assert list(value["root"]) in [["utf8"], ["bytes_b64"]]
    assert re.fullmatch(r"[pc]-[0-9]{8}T[0-9]{9}Z-[0-9a-f]{16}", value["id"])
    assert value["path"].endswith("/" + value["id"]) and "\\" not in value["path"]
    assert isinstance(value["complete"], bool)


def memory_vectors():
    vectors = []
    for scope, aggregation, method, stats in [
        ("cgroup", "cgroup_peak", "cgroup_memory_peak", None),
        ("root", "max_of_processes", "rusage_lifetime_max_phys_footprint", dict(interval_us="10000", samples=U64, incomplete_samples=U64)),
        ("root", "max_of_processes", "sampled_phys_footprint", dict(interval_us="10000", samples="1", incomplete_samples="0")),
    ]:
        sampled = method == "sampled_phys_footprint"
        vectors.append(dict(kind="peak_memory", value=U64, unit="bytes", scope=scope, aggregation=aggregation, completeness="partial" if sampled else "final", method=method, reason="sampled" if sampled else None, sampling=stats))
    for kind, mechanism, swap in [("cgroup_memory", "cgroup_memory_max", "zero"), ("cgroup_memory", "cgroup_memory_max", "not_limited"), ("sampled_memory", "sampled_phys_footprint", None)]:
        vectors.append(dict(kind=kind, configured="4097", installed="8192", mechanism=mechanism, effective_soft=None, effective_hard=None, swap=swap, outer=dict(kind="none" if kind == "sampled_memory" else "unknown"), normalised="8192", inherited_soft=None, inherited_hard=None))
    return vectors + [dict(kind="memory_sample_limit", bytes=U64), dict(kind="oom_kill_observed", count="1", oom="0"), "memory_events_unavailable", "memory_events_unreadable"]


def memory_measurement_read(value):
    assert all(k in value for k in ["kind", "value", "unit", "scope", "aggregation", "completeness", "method", "reason", "sampling"])
    assert value["kind"] in ["peak_memory", "peak_rss", "peak_working_set", "peak_job_commit", "cpu_time", "process_lifetime"]
    assert value["unit"] in ["bytes", "microseconds"]
    assert value["scope"] in ["root", "root_and_waited_descendants", "job", "cgroup"]
    assert value["aggregation"] in ["max_of_processes", "sum", "job_peak", "cgroup_peak"]
    assert value["completeness"] in ["partial", "final"]
    if value["value"] is not None: decimal(value["value"])
    method = value["method"]
    assert method == "rusage_lifetime_max_phys_footprint" or re.fullmatch(r"[a-z0-9_]{1,32}", method)
    if value["value"] is None or value["completeness"] == "partial": assert value["reason"] is not None
    if value["reason"] is not None: assert value["reason"] in ["unsupported_platform", "not_validated", "cleanup_not_confirmed", "accounting_failed", "not_delegated", "interface_unavailable", "sampled"]
    stats = value["sampling"]
    if method in ["rusage_lifetime_max_phys_footprint", "sampled_phys_footprint"]: assert stats is not None
    if stats is not None:
        assert value["kind"] == "peak_memory" and value["scope"] == "root" and value["aggregation"] == "max_of_processes" and value["unit"] == "bytes"
        assert method in ["rusage_lifetime_max_phys_footprint", "sampled_phys_footprint"]
        for key in ["interval_us", "samples", "incomplete_samples"]: decimal(stats[key])
        assert stats["interval_us"] == "10000" and int(stats["incomplete_samples"]) <= int(stats["samples"])
    return value


def verify_memory():
    values = json.loads((ROOT / "memory_vectors.json").read_bytes(), object_pairs_hook=unique)
    assert encode(values) == encode(memory_vectors())
    for value in values[:3]: memory_measurement_read(value)
    assert len(encode(values[0])) <= 364 and all(len(encode(v)) <= 475 for v in values[:3])
    assert all(len(encode(v)) <= 482 for v in values[3:6])
    print("memory: measurement/sampling, limits/swap, sample trigger and local OOM evidence vectors")


def resource_vectors():
    vectors = []
    for kind, configured, mechanism, outer in [
        ("cpu_time", "2", "rlimit_cpu", "none"),
        ("cgroup_pids", "4", "cgroup_pids_max", "unknown"),
    ]:
        for installed in [False, True]:
            cpu = kind == "cpu_time" and installed
            vectors.append(dict(kind=kind, configured=configured,
                installed=configured if installed else None, mechanism=mechanism,
                effective_soft="2" if cpu else None, effective_hard="3" if cpu else None,
                swap=None, outer=dict(kind=outer), normalised=configured,
                inherited_soft="4" if kind == "cpu_time" else None,
                inherited_hard="5" if kind == "cpu_time" else None))
    vectors += [dict(signal=signal, cpu_us="2000000") for signal in [24, 9]]
    for scope in ["local", "hierarchical"]:
        for provisional in [False, True]:
            vectors.append(dict(kind="pids_limit_hit", count="1", scope=scope, provisional=provisional))
    for signal in [24, 9]:
        vectors.append(dict(kind="root_exited", obs_seq=2, decision_pos=2, role="solution",
            status=dict(kind="signalled", signal=signal, core_dumped=False),
            provenance=dict(kind="natural"), memory_limit=False,
            cpu_limit=dict(signal=signal, cpu_us="2000000")))
    return vectors


def verify_resources():
    values = json.loads((ROOT / "resource_vectors.json").read_bytes(), object_pairs_hook=unique)
    assert encode(values) == encode(resource_vectors())
    assert all(len(encode(value)) <= 317 for value in values[-2:])
    print("resources: CPU/pids installation, CPU evidence, local/hierarchical pids notes and natural exit facts")


def validate_placeholder_schema(value):
    if not isinstance(value, dict) or value.get("document") not in ["fetch", "status", "ls"]:
        return
    version = value["schema"]
    assert version in ([1, 2, 3, 4] if value["document"] == "fetch" else [1, 2, 3])
    for p in value["problems"]:
        if value["document"] == "fetch" and "io" in p:
            assert version >= 4 and p["outcome"] in ["committed", "unchanged"] and p["placeholder"] is None
            assert list(p["io"]) == ["input", "output"]
            for name in p["io"].values():
                if name is not None: portable_name(name)
            if all(p["io"][side] is not None for side in ["input", "output"]):
                file_io_config(dict(**p["io"], stdin="null_device"))
        if value["document"] == "fetch" and p.get("provenance") is not None:
            provenance = p["provenance"]
            if "source" in provenance:
                assert version >= 3 and provenance["source"] == "file"
                assert "status" not in provenance and provenance["from_cache"] is False
                assert provenance["url"] == provenance["final_url"]
            else:
                assert type(provenance.get("status")) is int and provenance["status"] >= 0
        row, key = p, "placeholder" if value["document"] == "fetch" else "fetch"
        if value["document"] == "status":
            if p["fetch"] is None: continue
            row, key = p["fetch"], "state"
        if version == 1:
            assert key not in row
        else:
            tokens = ["created", "existing", "declined", "not_requested", "failed"] if key == "placeholder" else ["fetched", "not_fetched", "unknown"]
            assert key in row and (row[key] in tokens or row[key] is None and key != "state")
        if version >= 2 and value["document"] == "ls":
            assert (p["fetch"] is None) == (p["problem"].startswith("local:") or p["origin"] == "snapshot")
        for note in p.get("warnings", []) + p.get("findings", []):
            if note.get("kind") in ["placeholder_not_found", "placeholder_failed"]:
                assert version >= 2
                assert note["detail"] is None if note["kind"] == "placeholder_not_found" else note["detail"] in ["key_collision", "name_collision", "fetch_incomplete", "config", "busy", "io"]


def verify_placeholder_versions():
    import copy
    for name in ["fetch_placeholder.json", "status_placeholder.json", "ls_placeholder.json"]:
        value = json.loads((ROOT / name).read_bytes())
        validate_placeholder_schema(value)
        legacy = copy.deepcopy(value)
        legacy["schema"] = 1
        try:
            validate_placeholder_schema(legacy)
        except AssertionError:
            pass
        else:
            raise AssertionError("schema 1 accepted a schema-2 member")
        p = legacy["problems"][0]
        if legacy["document"] == "status": del p["fetch"]["state"]
        else: del p["placeholder" if legacy["document"] == "fetch" else "fetch"]
        validate_placeholder_schema(legacy)
        invalid = copy.deepcopy(value)
        p = invalid["problems"][0]
        if invalid["document"] == "status": p["fetch"]["state"] = "future"
        else: p["placeholder" if invalid["document"] == "fetch" else "fetch"] = "future"
        try:
            validate_placeholder_schema(invalid)
        except AssertionError:
            pass
        else:
            raise AssertionError("accepted unknown placeholder/fetch token")


def verify_saved_page_versions():
    import copy
    value = json.loads((ROOT / "fetch_saved_page.json").read_bytes())
    validate_placeholder_schema(value)
    invalid = []
    for version in [1, 2, 5]:
        doc = copy.deepcopy(value)
        doc["schema"] = version
        invalid.append(doc)
    for key, member in [("source", "other"), ("status", 200), ("from_cache", True),
                        ("final_url", "https://cses.fi/problemset/task/2")]:
        doc = copy.deepcopy(value)
        doc["problems"][0]["provenance"][key] = member
        invalid.append(doc)
    for doc in invalid:
        try:
            validate_placeholder_schema(doc)
        except AssertionError:
            pass
        else:
            raise AssertionError("accepted invalid saved-page provenance")
    online = json.loads((ROOT / "fetch.json").read_bytes())
    for version in [2, 3, 4]:
        online["schema"] = version
        online["problems"][0].pop("io", None)
        validate_placeholder_schema(online)


def verify_fetch_io():
    import copy
    vectors = json.loads((ROOT / "fetch_file_io.json").read_bytes())
    for vector in vectors:
        validate_placeholder_schema(vector)
        assert vector["schema"] == 4
        for key, value in [("schema", 3), ("outcome", "failed"), ("placeholder", "created"),
                           ("io", dict(input="../x.in", output=None)),
                           ("io", dict(input="a/b.in", output=None)),
                           ("io", dict(input="paint.in", output="PAINT.IN")),
                           ("io", dict(input="paint.in"))]:
            invalid = copy.deepcopy(vector)
            if key == "schema": invalid[key] = value
            else: invalid["problems"][0][key] = value
            try:
                validate_placeholder_schema(invalid)
            except AssertionError:
                pass
            else:
                raise AssertionError("accepted invalid fetch io")
    assert [v["problems"][0]["warnings"][0]["kind"] for v in vectors] == ["file_io_recorded", "file_io_changed"]
    print("fetch schema 4: file names, nullable sides, warning details and invalid declarations")


def validate_query_schema(value):
    if not isinstance(value, dict):
        return
    kind = value.get("document")
    if kind not in ["ls", "status", "search"] or value["schema"] != schema_version(kind):
        return
    assert "query" in value and (value["query"] is None or isinstance(value["query"], str))
    for key in (["hits"] if kind == "search" else ["problems", "contests"] if kind == "ls" else ["problems"]):
        for row in value[key]:
            if "score" in row:
                assert type(row["score"]) is int and 0 <= row["score"] <= 2**63 - 1
            if kind == "ls" and key == "problems":
                dates = ["created_at", "updated_at", "solved_at", "archived_at"]
                fields = row["date_only"]
                assert isinstance(fields, list) and fields == [field for field in dates if field in fields]
                for field in fields:
                    assert isinstance(row[field], str) and re.fullmatch(r"\d{4}-\d{2}-\d{2}T00:00:00\.000Z", row[field])


def verify_query_versions():
    import copy
    for name in ["ls.json", "status.json", "search.json"]:
        value = json.loads((ROOT / name).read_bytes())
        validate_query_schema(value)
        rows = "hits" if value["document"] == "search" else "problems"
        scored = copy.deepcopy(value)
        scored["query"] = "title:sample"
        scored[rows][0]["score"] = 2**63 - 1
        validate_query_schema(scored)
        invalid = []
        missing = copy.deepcopy(value)
        del missing["query"]
        invalid.append(missing)
        wrong_query = copy.deepcopy(value)
        wrong_query["query"] = 1
        invalid.append(wrong_query)
        for score in [-1, True, "1", 2**63]:
            doc = copy.deepcopy(scored)
            doc[rows][0]["score"] = score
            invalid.append(doc)
        if value["document"] == "ls":
            for fields in [None, ["title"], ["created_at", "created_at"], ["archived_at"]]:
                doc = copy.deepcopy(value)
                doc[rows][0]["date_only"] = fields
                invalid.append(doc)
        for doc in invalid:
            try:
                validate_query_schema(doc)
            except (AssertionError, KeyError):
                pass
            else:
                raise AssertionError("accepted invalid query extension")
    archived = json.loads((ROOT / "ls_archived.json").read_bytes())
    # Archive summaries retain normalized instants, without date-only provenance.
    summary = json.loads((ROOT.parents[2] / "archive/fixtures/summary.json").read_bytes())
    assert archived["problems"][0]["created_at"] == summary["created_at"]
    assert archived["problems"][0]["date_only"] == []
    print("query schemas: ls/status 3, search 2; typed query/score and date-only provenance")


def verify():
    verify_fetch_io()
    verify_placeholder_versions()
    verify_saved_page_versions()
    verify_query_versions()
    files = sorted(ROOT.glob("*.json"))
    for path in files:
        raw = path.read_bytes()
        value = json.loads(raw, object_pairs_hook=unique)
        assert encode(value) == raw, path
        if path.name == "transferred_record.json":
            # E §2/§6 internal metadata has no report document kind.
            assert list(value) == ["schema", "platform", "spec", "execution", "transcript", "cpu_limit", "stdout", "stderr", "output_file", "measurements", "limits", "supervisor_errors", "notes"], path
            assert raw.startswith(b'{"schema":1,"platform":"unix",'), path
            assert value["execution"] == {"kind": "transferred"}, path
        elif "schema" in value:
            version = 1 if path.name == "schema1_passing.json" else schema_version(value.get("document"))
            assert raw.startswith(f'{{"schema":{version},"document":'.encode()), path
        vectors = value if isinstance(value, list) else [value]
        for vector in vectors:
            validate_placeholder_schema(vector)
            validate_query_schema(vector)
            if not isinstance(vector, dict) or vector.get("document") != "fetch":
                continue
            assert list(vector) == ["schema", "document", "platform", "selection", "problems", "network", "cancelled"], path
            assert list(vector["selection"]) == ["kind", "identity", "url", "members"], path
            assert vector["selection"]["kind"] in ["problem", "contest", "problem_set"]
            assert len(vector["problems"]) <= vector["selection"]["members"] <= 50
            assert list(vector["network"]) == ["wire_requests", "connection_attempts", "redirects", "retries", "revalidated", "offline", "elapsed_ms", "budget_requests", "budget_seconds"]
            assert isinstance(vector["network"]["elapsed_ms"], str)
            assert vector["network"]["budget_requests"] == 200 and vector["network"]["budget_seconds"] == 900
            assert len({p["identity"] for p in vector["problems"]}) == len(vector["problems"])
            for problem in vector["problems"]:
                assert list(problem) == ["identity", "outcome", "failure", "provenance", "warnings", "findings", "txn", "placeholder"] + (["io"] if "io" in problem else [])
                if "io" in problem:
                    assert problem["outcome"] in ["committed", "unchanged"] and problem["placeholder"] is None
                    assert list(problem["io"]) == ["input", "output"]
                    for name in problem["io"].values():
                        if name is not None: portable_name(name)
                if problem["provenance"] is not None:
                    provenance = problem["provenance"]
                    if "source" in provenance:
                        assert list(provenance) == ["url", "final_url", "fetched_at", "body_sha256", "from_cache", "source"]
                    else:
                        assert list(provenance) == ["url", "final_url", "fetched_at", "status", "body_sha256", "from_cache"]
                    assert re.fullmatch(r"[0-9a-f]{64}", provenance["body_sha256"])
                    assert isinstance(provenance["from_cache"], bool)
                assert problem["outcome"] in ["committed", "unchanged", "conflict", "refused", "failed", "rolled_back", "cancelled"]
                if problem["failure"] is not None:
                    assert list(problem["failure"]) == ["class", "reason", "http_status", "retry_at"]
                    assert problem["failure"]["class"] in ["auth_required", "challenge", "rate_limited", "not_found", "not_available", "unsupported", "unrecognized", "parser_failure", "network", "offline_miss"]
                for note in problem["warnings"] + problem["findings"]:
                    assert list(note) == ["kind", "ordinal", "test", "detail"]
            if vector["cancelled"]:
                assert any(p["outcome"] == "cancelled" for p in vector["problems"])
        for vector in vectors:
            if not isinstance(vector, dict) or vector.get("document") != "status":
                continue
            for problem in vector["problems"]:
                state = problem["fetch"]
                if state is None:
                    continue
                assert list(state) == ["record", "attempted_at", "outcome", "txn", "recovered", "incomplete", "state"]
                assert state["record"] in ["missing", "unreadable", "malformed", "too_new", "valid"]
                assert state["incomplete"] in [None, "pending", "committed", "finished", "undetermined"]
                for key in ["attempted_at", "outcome", "recovered"]:
                    assert (state[key] is not None) == (state["record"] == "valid")
        if isinstance(value, dict) and value.get("document") == "status":
            for problem in value["problems"]:
                assert "findings" in problem, path
                assert list(problem["submit"]) == ["state", "id", "mode", "tested"], path
                assert problem["submit"]["state"] in ["none", "current", "stale", "unknown"], path
                for target in problem["targets"]:
                    assert list(target) == ["target", "fact_state", "comparison", "last_verdict", "finished_at", "capture_check", "judge"]
                    assert target["judge"] in ["none", "unchanged", "changed", "unknown"]
        if isinstance(value, dict) and value.get("document") == "ls":
            ls_header = ["query", "platform"] if value["kind"].startswith("archived") else ["platform", "query"]
            assert list(value) == ["schema", "document"] + ls_header + ["kind", "problems", "contests", "invalid"], path
            assert value["kind"] in ["problems", "contests", "archived", "archived_contests"], path
            assert not value["contests" if value["kind"] in ["problems", "archived"] else "problems"], path
            for source in value["invalid"]:
                assert list(source) == ["path", "kind", "field", "message"], path
                assert list(source["path"]) in [["utf8"], ["bytes_b64"]], path
                assert (source["field"] is not None) == (source["kind"] == "invalid_field"), path
            for problem in value["problems"]:
                assert list(problem) == ["problem", "origin", "title", "fetch", "tags", "user_status", "effective_status", "created_at", "updated_at", "solved_at", "archived_at", "date_only", "contests", "findings", "snapshot"] + (["score"] if "score" in problem else []), path
                assert problem["origin"] in ["active", "snapshot"], path
                verify_snapshot(problem["snapshot"], problem["origin"] == "snapshot")
                invalid_status = any(finding["field"] == "status" for finding in problem["findings"])
                assert problem["effective_status"] == (None if invalid_status else problem["user_status"] or "new"), path
                assert problem["contests"] == sorted(problem["contests"]), path
            for contest in value["contests"]:
                assert list(contest) == ["contest", "identity", "tags", "members", "counts", "unresolved", "invalid", "findings", "snapshot"] + (["score"] if "score" in contest else []), path
                counts = contest["counts"]
                builtins = ["new", "in-progress", "solved", "skipped"]
                expected = sorted(counts, key=lambda row: (0, builtins.index(row["status"])) if row["status"] in builtins else (1, row["status"]))
                assert counts == expected, path
                assert all(row["count"] > 0 for row in counts), path
                verify_snapshot(contest["snapshot"], value["kind"] == "archived_contests")
                if contest["snapshot"] is None:
                    assert sum(row["count"] for row in counts) + contest["unresolved"] + contest["invalid"] == contest["members"], path
                else:
                    assert counts == [], path
        if isinstance(value, dict) and value.get("document") == "search":
            assert list(value) == ["schema", "document", "query", "platform", "terms", "notes", "archives", "hits", "findings", "incomplete", "incomplete_reasons", "entries", "bytes_read"], path
            assert 1 <= len(value["terms"]) <= 16, path
            assert all(0 < len(term.encode()) <= 256 for term in value["terms"]), path
            reasons = ["entry_limit", "byte_limit", "notes_truncated", "unreadable_source", "cancelled"]
            assert value["incomplete_reasons"] == [r for r in reasons if r in value["incomplete_reasons"]], path
            assert value["incomplete"] == bool(value["incomplete_reasons"]), path
            assert 0 <= value["entries"] <= 100000, path
            assert isinstance(value["bytes_read"], str) and 0 <= int(value["bytes_read"]) <= 67108864, path
            for hit in value["hits"]:
                assert list(hit) == ["problem", "origin", "fields", "notes_lines", "notes_lines_dropped", "notes_truncated", "snapshot"] + (["score"] if "score" in hit else []), path
                assert hit["origin"] in ["active", "snapshot"], path
                verify_snapshot(hit["snapshot"], hit["origin"] == "snapshot")
                fields = ["identity", "title", "url", "tags", "status", "notes"]
                assert hit["fields"] == [f for f in fields if f in hit["fields"]], path
                assert len(hit["notes_lines"]) <= 16 and all(n > 0 for n in hit["notes_lines"]), path
                assert hit["notes_lines"] == sorted(set(hit["notes_lines"])), path
                assert "notes" in hit["fields"] or not hit["notes_lines"], path
            for source in value["findings"]:
                assert list(source) == ["path", "kind", "field", "message"], path
                assert list(source["path"]) in [["utf8"], ["bytes_b64"]], path
        for report in [value, value.get("report") if isinstance(value, dict) else None]:
            if isinstance(report, dict) and report.get("document") == "job_report":
                job_report_members(report, path)
    org = json.loads((ROOT / "status_invalid_fields.json").read_bytes())["problems"][0]
    assert org["tags"] == ["dp", "DP"] and org["user_status"] == "Working on it"
    assert [f["field"] for f in org["findings"]] == ["tags", "status"]
    notes = json.loads((ROOT / "notes.json").read_bytes())
    assert [n["state"] for n in notes] == ["created", "existing", "absent"]
    assert all(list(n) == ["schema", "document", "platform", "problem", "path", "state"] for n in notes)
    print(f"{len(files)} golden fixtures: compact UTF-8, unique members, canonical order/prefix")
    assert 2868 + 35 + 13 + 22 + 18 + 12 + 15 + 19 + 13 + 22 == 3037 <= 3584
    for binary in [False, True]:
        refusal = json.loads((ROOT / "refusal.json").read_bytes())
        head = header(binary)
        for key in ["job", "workspace", "problem", "result", "warnings", "warnings_dropped", "events", "timing", "persistence"]:
            refusal[key] = head[key]
        refusal["refusal"] = dict([("class", TOKEN), ("error", dict(kind=TOKEN, message=TEXT, path=native(256, binary))), ("diagnostics", [diagnostic(binary)] * 64), ("diagnostics_dropped", U32)])
        rows = [("Cause", cause(), 129, 129), ("class", cls(), 1122, 1122), ("non-infrastructure class", signal(), 169, 169), ("execution summary", execution(), 804, 804), ("stream", stream(), 608, 608), ("Sampling", sampling(), 115, 115), ("Measurement", dict(measurement(), sampling=sampling()), 475, 475), ("Measurement null sampling", measurement(), 364, 364), ("OomKillObserved", oom_note(), 103, 103), ("InstalledLimit", limit(), 482, 482), ("RunSummary", summary(), 8749, 9216), ("Ref", reference(), 451, 451), ("executions entry", entry(binary), 10826, 11264), ("tests entry with diagnostic", test(signal(), check()), 3037, 3584), ("tests entry infrastructure", test(cls(), dict(kind="passed")), 3037, 3584), ("aggregate", aggregate(), 224, 256), ("warning", warning(binary), 741, 768), ("hook", hook(), 244, 244), ("capture", capture(binary), 13311, 13311), ("build", build(binary), 7176, 7176), ("report header", head, 120967, 163840), ("Diagnostic", diagnostic(binary), 1237, 1237), ("refusal", refusal, 104018, 110592), ("run_finished event", dict(event="run_finished", seq=U64, run="r99999", summary=summary()), 8848, 9216), ("output_chunk event", dict(event="output_chunk", seq=U64, run="r99999", stream=TOKEN, bytes=dict(bytes_b64=base64.b64encode(b"\xff" * 4096).decode())), 5621, 8192)]
        # Every shape uses the same header allowance.
        assert len(encode(head)) <= 163840
        for name, value, total, bound in rows:
            actual = len(encode(value))
            assert actual <= total and actual <= bound, (name, binary, actual, total, bound)
            print(f"{'base64' if binary else 'utf8'} {name}: {actual} <= table {total} <= bound {bound}")
    errors = json.loads((ROOT / "persist_errors.json").read_bytes())
    assert errors == [dict(kind=kind) for kind in ["timeout", "queue_full", "cancelled", "worker_unavailable"]] + [dict(kind="io", os_error=None, message="publication failed")]
    assert all(len(encode(error)) <= 337 for error in errors)
    cwd = json.loads((ROOT / "cwd_unmeasured_summaries.json").read_bytes())
    base = json.loads((ROOT / "run_finished.json").read_bytes())["summary"]
    assert cwd == [dict(base, notes=["cwd_unmeasured_" + reason])
                   for reason in ["timeout", "io", "cancelled"]]
    assert all(len(value["notes"][0]) <= 32 and
               value["cwd_overflow_bytes"] is None for value in cwd)
    # Exact length of a complete serialization, counting all list commas.
    actual = len(encode(header())) + 10_000 * sum(len(encode(v)) for v in [entry(), test(signal(), check()), aggregate()]) + 3 * 9999
    table = 120954 + 14344 * 10_000
    bound = shaped_bound(10_000, 10_000, 10_000)
    assert actual <= table <= bound
    assert 2 * bound == 302_407_680 > 272 * 1024**2
    print(f"10000 full entries: {actual} <= table {table} <= reservation {bound}")
    verify_file_io()
    verify_judging()
    verify_roles()
    verify_judge_fingerprints()
    verify_judged_summaries()
    verify_stress()
    verify_memory()
    verify_resources()
    verify_sessions()
    verify_persistent_report()


def judge_fingerprint_vectors():
    """Config §9.1.3, independently of the Rust encoder and SHA writer."""
    def integer(v):
        return v.to_bytes(8, "little")

    def string(v):
        v = v.encode() if isinstance(v, str) else v
        return integer(len(v)) + v

    def strings(v):
        return integer(len(v)) + b"".join(map(string, v))

    def stage(argv):
        # argv tag, command, cwd=run, empty env_remove and env.
        return b"\0" + strings(argv) + b"\0\0" + integer(0) * 2

    def role(token, prebuilt, shell=False):
        result = b"\1" + string(token) + string("simple" if prebuilt else "testlib")
        result += bytes([int(prebuilt)]) + integer(2)
        result += string("a") + string(b"X") + string("z") + string(b"\0\xff")
        result += strings(["a"])
        if not prebuilt:
            result += strings([])
        result += strings(["z"])
        if not prebuilt:
            result += string("python") + b"\1" + string("E")
            if shell:
                settings = b"\1" + strings(["sh", "-c"]) + string("echo {}") + strings(["{entry}", "x"])
                settings += b"\0\0" + strings(["A", "Z"]) + integer(2)
                settings += string("OFF") + b"\0" + string("X") + b"\1" + string("v")
                result += b"\1" + settings * 2
            else:
                result += b"\1" + stage(["cc", "{sources}"]) + stage(["run", "{entry}"])
        if shell:
            return result + b"\0\0\1" + integer(12) + string("argv")
        result += b"\1" + integer(1_234_000) + b"\1" + integer(10) + b"\0"
        return result + string("none")

    check = dict(kind="checker", answer="file", scoring=dict(kind="pass_fail"), interactive=None)
    prefix = string("cpf-fp-judge-v1") + string(encode(check))
    cases = [
        ("absent", b"\0\0\0"),
        ("built", role("checker", False) + b"\0\0"),
        ("prebuilt", role("checker", True) + b"\0\0"),
        ("all_roles", role("checker", True) + role("validator", False) + role("interactor", False)),
    ]
    inputs = [(name, prefix + data) for name, data in cases]
    interactive = dict(kind="interactive", answer="none", scoring=dict(kind="points", scale="100", aggregation="min"),
                       interactive=dict(checking="interactor_checker", mode="relay", persistent=False, idle_us="1000000", early_reader_close=True,
                                        interactor_allowance_us="2000000", peer_allowance_us="3000000", solution_seed="env", interactor_seed="argv"))
    data = string("cpf-fp-judge-v1") + string(encode(interactive)) + b"\0\0" + role("interactor", False, shell=True)
    inputs.append(("interactive_shell", data))
    return [dict(name=name, input_hex=data.hex(), sha256=hashlib.sha256(data).hexdigest()) for name, data in inputs]


def verify_judge_fingerprints():
    vectors = json.loads((ROOT / "judge_fingerprints.json").read_bytes())
    assert vectors == judge_fingerprint_vectors()
    print("judge fingerprint: 5 independent full byte/SHA-256 vectors")


def judged_summary_vectors():
    templates = [f"2/3 passed ({p} checker)" for p in ["simple", "testlib"]]
    templates += [f"2/3 passed (interactive, checking {c})"
                  for c in ["interactor", "checker", "interactor and checker"]]
    templates += [f"12.5/100 points ({a}) over 3 tests" for a in ["sum", "min"]]
    templates += ["incomplete: 2 tests without a score"]
    return [t + " (inputs validated) (interrupted after completion)" for t in templates]


def verify_judged_summaries():
    vectors = json.loads((ROOT / "judged_summaries.json").read_bytes())
    assert vectors == judged_summary_vectors()
    assert all("accepted" not in v and "correct" not in v for v in vectors)
    print("judged summaries: checker, interactive, points, incomplete and validated-input suffix")




def session_base(verdict):
    return dict(persistent=None, policy="interactive_v7", checking="interactor", mode="relay", verdict=verdict,
                decided_by=dict(kind="invariant", rule="emission"), facts=[],
                deadlines=dict(solution_us="1000000", interactor_us="2000000", session_us="3000000", peer_allowance_us="1000000", idle_us=None),
                directions=[], transcript=dict(kind="removed", format=None),
                seeds=dict(solution=dict(kind="none"), interactor=dict(kind="env", value="42")),
                early_reader_close=False, sigpipe_normalised=False,
                timing=dict(elapsed_us="123", solution_cpu_us=None, interactor_cpu_us=None), idle=None)


def session_push(events, kind, **payload):
    if kind == "root_exited":
        cpu = payload.pop("cpu_limit", None)
        payload.setdefault("memory_limit", False)
        payload["cpu_limit"] = cpu
    seq = len(events)
    decision = seq
    if kind == "validation_done":
        decision = next(e["obs_seq"] for e in events if e["kind"] == "root_exited" and e["role"] == payload["role"])
    elif kind == "authority_complete":
        decision = events[-1]["decision_pos"]
    events.append(dict(kind=kind, obs_seq=seq, decision_pos=decision, **payload))
    return seq


def session_closed(verdict, signal_status=False, peer=False):
    value = session_base(verdict)
    events, kind = value["facts"], verdict["kind"]
    session_push(events, "started", role="solution")
    session_push(events, "started", role="interactor")
    cause = dict(wall_deadline=dict(kind="peer_allowance_expired") if peer else dict(kind="own_limit", limit="wall"),
                 output_budget=dict(kind="own_limit", limit="dialogue_output"), memory_limit=dict(kind="own_limit", limit="memory"), session_limit=dict(kind="session_limit"), idle=dict(kind="idle")).get(kind)
    decision = None
    if kind == "cancelled":
        decision = dict(kind="cancelled", fact=session_push(events, "cancel_requested"))
    if kind == "infrastructure":
        decision = dict(kind="infrastructure", fact=session_push(events, "infrastructure", detail=dict(kind="supervisor", text=dict(text="failure", truncated=False)), suppressed=0))
    stop = session_push(events, "stop_requested", role="solution", cause=cause) if cause else None
    status = dict(kind="exited", code=0, ntstatus=None)
    if kind == "cpu_time_limit": status = dict(kind="signalled", signal=24, core_dumped=False)
    if kind == "runtime_error":
        status = dict(kind="signalled", signal=9, core_dumped=False) if signal_status else dict(kind="exited", code=1, ntstatus=None)
    exited = session_push(events, "root_exited", role="solution", status=status, provenance=dict(kind="natural") if stop is None else dict(kind="stopped", by=stop), cpu_limit=dict(signal=24, cpu_us="2000000") if kind == "cpu_time_limit" else None)
    session_push(events, "cleanup_result", role="solution", cleanup=dict(kind="confirmed"))
    code = (1 if verdict["fail"] == "wrong_answer" else 2) if kind == "rejected" else 7 if kind == "scored" else 0
    session_push(events, "root_exited", role="interactor", status=dict(kind="exited", code=code, ntstatus=None), provenance=dict(kind="natural"))
    session_push(events, "cleanup_result", role="interactor", cleanup=dict(kind="unverified", reason="namespace_unknown") if kind == "unchecked" else dict(kind="confirmed"))
    result = dict(kind="ok", result=dict(kind="passed"))
    if kind == "rejected":
        result = dict(kind="ok", result=dict(kind="rejected", fail=verdict["fail"]))
    elif kind == "scored":
        result = dict(kind="ok", result=dict(kind="scored", raw=verdict["raw"], scale=verdict["scale"]))
    elif kind == "checker_failed":
        result = dict(kind="failed", **{"class": verdict["class"]}, reason=verdict["reason"])
    elif kind == "unchecked":
        result = dict(kind="unverified")
    validation = session_push(events, "validation_done", role="interactor", outcome=result)
    authority = None
    if result["kind"] == "ok" and result["result"]["kind"] in ["passed", "scored"]:
        authority = session_push(events, "authority_complete", result=result["result"])
    if decision is None:
        if kind in ["passed", "scored"]:
            decision = dict(kind="authority", fact=authority)
        elif kind in ["rejected", "checker_failed", "unchecked"]:
            decision = dict(kind="decisive", fact=validation)
        elif kind in ["runtime_error", "cpu_time_limit"]:
            decision = dict(kind="decisive", fact=exited)
        elif kind == "internal_policy_error":
            decision = dict(kind="invariant", rule="emission")
        else:
            decision = dict(kind="decisive", fact=stop)
    value["decided_by"] = decision
    if kind == "internal_policy_error":
        events.pop()
    return value


def session_vectors():
    values = [session_closed(dict(kind="passed")),
              session_closed(dict(kind="rejected", fail="wrong_answer", role="interactor")),
              session_closed(dict(kind="rejected", fail="presentation_error", role="interactor")),
              session_closed(dict(kind="scored", raw="12.5", scale="100", role="interactor")),
              session_closed(dict(kind="wall_deadline")), session_closed(dict(kind="wall_deadline"), peer=True),
              session_closed(dict(kind="output_budget")), session_closed(dict(kind="runtime_error"), signal_status=True),
              session_closed(dict(kind="runtime_error")), session_closed(dict(kind="session_limit")), session_closed(dict(kind="idle")),
              session_closed(dict(kind="checker_failed", **{"class": "report_invalid"}, role="interactor", reason="report_malformed")),
              session_closed(dict(kind="unchecked", reason="checking_unverified")), session_closed(dict(kind="cancelled")),
              session_closed(dict(kind="infrastructure")), session_closed(dict(kind="internal_policy_error"))]
    skipped = session_closed(dict(kind="rejected", fail="wrong_answer", role="interactor"))
    skipped["checking"] = "interactor_checker"
    session_push(skipped["facts"], "checker_skipped", reason="not_eligible")
    values.append(skipped)
    unstarted = session_base(dict(kind="infrastructure"))
    for role in ["solution", "interactor"]:
        session_push(unstarted["facts"], "not_started", role=role, reason=dict(kind="create_failed", code=-1, text=dict(text="creation failed", truncated=False)))
    seq = session_push(unstarted["facts"], "infrastructure", detail=dict(kind="not_started", text=dict(text="creation failed", truncated=False)), suppressed=1)
    unstarted["decided_by"] = dict(kind="infrastructure", fact=seq)
    values.append(unstarted)
    pair = session_base(dict(kind="cancelled"))
    pair["checking"] = "checker"
    session_push(pair["facts"], "cancel_requested")
    pair["decided_by"] = dict(kind="transferred", role="solution")
    values.append(pair)
    checker = session_closed(dict(kind="passed"))
    checker["facts"].pop()
    checker.update(checking="checker", verdict=dict(kind="cancelled"), decided_by=dict(kind="transferred", role="checker"))
    session_push(checker["facts"], "cancel_requested")
    values.append(checker)
    values.append(session_closed(dict(kind="memory_limit")))
    values.append(session_closed(dict(kind="cpu_time_limit")))
    return values


def bounded_fact_text():
    result = ""
    for char in "\0\n\"\\🦀" * 1000:
        if len(encode(result + char)) - 2 > 256:
            break
        result += char
    return dict(text=result, truncated=True)


def session_fact_vectors():
    text = bounded_fact_text()
    facts = [dict(kind="started", role=r) for r in ["solution", "interactor", "checker"]] + [dict(kind="cancel_requested")]
    facts += [dict(kind="checker_skipped", reason=r) for r in ["not_eligible", "cancelled"]]
    facts += [dict(kind="not_started", role="interactor", reason=dict(kind=k, code=I32, text=text)) for k in
              ["unsupported", "cancelled_before_start", "worker", "cleanup_capacity", "unsupported_limit", "invalid_limit", "limit", "create_failed", "setup", "retention_budget", "spec_too_large"]]
    causes = [dict(kind="own_limit", limit=r) for r in ["wall", "dialogue_output", "memory"]]
    causes += [dict(kind=r) for r in ["peer_allowance_expired", "session_limit", "idle"]]
    causes += [dict(kind="teardown", reason=r) for r in ["peer_decided", "cancel", "infrastructure"]]
    facts += [dict(kind="stop_requested", role="interactor", cause=c) for c in causes]
    statuses = [dict(kind="exited", code=c, ntstatus=n) for c, n in
                [(I32, None), (U32, None), (0xc0000005, "status_access_violation"), (0xc000001d, "status_illegal_instruction"),
                 (0xc0000094, "status_integer_divide_by_zero"), (0xc00000fd, "status_stack_overflow")]]
    statuses += [dict(kind="signalled", signal=I32, core_dumped=False), dict(kind="unknown")]
    facts += [dict(kind="root_exited", role="interactor", status=s, provenance=p, memory_limit=False, cpu_limit=None) for s in statuses for p in [dict(kind="natural"), dict(kind="stopped", by=U32)]]
    cleanups = [dict(kind="released"), dict(kind="confirmed"), dict(kind="incomplete", survivors=U32)]
    cleanups += [dict(kind="unverified", reason=r) for r in ["namespace_unknown", "proc_filtered", "io", "root_not_observed", "observer_failed", "malformed", "scan_incomplete", "unsupported", "info_failed", "truncated", "query_failed"]]
    facts += [dict(kind="cleanup_result", role="interactor", cleanup=c) for c in cleanups]
    results = [dict(kind="passed"), dict(kind="rejected", fail="wrong_answer"), dict(kind="rejected", fail="presentation_error"), dict(kind="scored", raw="999999999.999999999", scale="1000000000")]
    for result in results:
        facts += [dict(kind="validation_done", role="interactor", outcome=dict(kind="ok", result=result)), dict(kind="authority_complete", result=result)]
    for cls, reason in [("declared_fail", "declared_fail"), ("report_invalid", "report_undecodable"), ("protocol_unsupported", "outcome_unsupported"), ("artefact_invalid", "tout_not_regular")]:
        facts.append(dict(kind="validation_done", role="interactor", outcome=dict(kind="failed", **{"class": cls}, reason=reason)))
    facts += [dict(kind="validation_done", role="interactor", outcome=dict(kind=k)) for k in ["unverified", "not_read"]]
    facts += [dict(kind="infrastructure", detail=dict(kind=k, text=text), suppressed=U32) for k in ["not_started", "unknown_termination", "cleanup_incomplete", "transport", "supervisor", "judge_extraction"]]
    return [dict(kind=f.pop("kind"), obs_seq=U32, decision_pos=U32, **f) for f in facts]


SESSION_MEMBERS = ["persistent", "policy", "checking", "mode", "verdict", "decided_by", "facts", "deadlines", "directions", "transcript", "seeds", "early_reader_close", "sigpipe_normalised", "timing", "idle"]
SESSION_VERDICTS = dict(passed=[], rejected=["fail", "role"], scored=["raw", "scale", "role"], wall_deadline=[], output_budget=[], memory_limit=[], cpu_time_limit=[], runtime_error=[], session_limit=[], idle=[], checker_failed=["class", "role", "reason"], unchecked=["reason"], cancelled=[], infrastructure=[], internal_policy_error=[])
FACT_MEMBERS = dict(started=["role"], not_started=["role", "reason"], checker_skipped=["reason"], stop_requested=["role", "cause"], cancel_requested=[], root_exited=["role", "status", "provenance", "memory_limit", "cpu_limit"], cleanup_result=["role", "cleanup"], validation_done=["role", "outcome"], authority_complete=["result"], infrastructure=["detail", "suppressed"])


def object_string_vectors(value):
    """Each schema string replaced by Serde's alternative unit-enum form."""
    if isinstance(value, str):
        yield "", {value: None}
    elif isinstance(value, dict):
        for key, member in value.items():
            for path, replacement in object_string_vectors(member):
                invalid = value.copy()
                invalid[key] = replacement
                yield f"/{key}{path}", invalid
    elif isinstance(value, list):
        for index, member in enumerate(value):
            for path, replacement in object_string_vectors(member):
                invalid = value.copy()
                invalid[index] = replacement
                yield f"/{index}{path}", invalid


def session_test_fields(value):
    if value["session"] is not None:
        assert value["check"] is None and value["diagnostic"] is False


def session_score_pair(value):
    scale = score(value["scale"])
    assert 10**9 <= scale <= 10**18 and scale % 10**9 == 0
    assert len(value["raw"]) <= 20 and len(value["scale"]) <= 20
    assert score(value["raw"]) <= score(value["scale"])


def session_fact(value):
    kind = value["kind"]
    assert kind in FACT_MEMBERS
    assert all(k in value for k in ["obs_seq", "decision_pos"] + FACT_MEMBERS[kind])
    for key in ["obs_seq", "decision_pos"]:
        assert type(value[key]) is int and 0 <= value[key] <= U32
    if "role" in value:
        assert value["role"] in ["solution", "interactor", "checker"]
    if kind == "checker_skipped":
        assert value["reason"] in ["not_eligible", "cancelled"]
    if kind == "validation_done":
        assert value["role"] != "solution"
        outcome = value["outcome"]
        assert outcome["kind"] in ["ok", "failed", "unverified", "not_read"]
        if outcome["kind"] == "ok":
            session_authority(outcome["result"])
        elif outcome["kind"] == "failed":
            assert outcome["class"] in ["declared_fail", "protocol_unsupported", "report_invalid", "artefact_invalid"]
            assert outcome["reason"] in JUDGE_REASONS
    if kind == "authority_complete":
        session_authority(value["result"])
    if kind == "stop_requested":
        cause = value["cause"]
        assert cause["kind"] in ["own_limit", "peer_allowance_expired", "session_limit", "idle", "teardown"]
        if cause["kind"] == "own_limit":
            assert cause["limit"] in ["wall", "dialogue_output", "memory"]
        if cause["kind"] == "teardown":
            assert cause["reason"] in ["peer_decided", "cancel", "infrastructure"]
    text = None
    if kind == "not_started":
        reason = value["reason"]
        assert reason["kind"] in ["unsupported", "cancelled_before_start", "worker", "cleanup_capacity", "unsupported_limit", "invalid_limit", "limit", "create_failed", "setup", "retention_budget", "spec_too_large"]
        i32(reason["code"])
        text = reason["text"]
    if kind == "infrastructure":
        assert value["detail"]["kind"] in ["not_started", "unknown_termination", "cleanup_incomplete", "transport", "supervisor", "judge_extraction"]
        assert type(value["suppressed"]) is int and 0 <= value["suppressed"] <= U32
        text = value["detail"]["text"]
    if text is not None:
        assert isinstance(text["text"], str) and type(text["truncated"]) is bool
        assert len(encode(text["text"])) - 2 <= 256
    if kind == "root_exited":
        assert type(value["memory_limit"]) is bool
        cpu = value["cpu_limit"]
        if cpu is not None:
            assert list(cpu) == ["signal", "cpu_us"] and cpu["signal"] in [9, 24]
            decimal(cpu["cpu_us"])
            assert value["status"]["kind"] == "signalled" and value["status"]["signal"] == cpu["signal"]
            assert value["provenance"]["kind"] == "natural"
        status = value["status"]
        assert status["kind"] in ["exited", "signalled", "unknown"]
        if status["kind"] == "exited":
            assert type(status["code"]) is int and I32 <= status["code"] <= U32
            assert status["ntstatus"] == {0xc0000005: "status_access_violation", 0xc000001d: "status_illegal_instruction", 0xc0000094: "status_integer_divide_by_zero", 0xc00000fd: "status_stack_overflow"}.get(status["code"])
        if status["kind"] == "signalled":
            i32(status["signal"])
            assert type(status["core_dumped"]) is bool
        provenance = value["provenance"]
        assert provenance["kind"] in ["natural", "stopped"]
        if provenance["kind"] == "stopped":
            assert type(provenance["by"]) is int and 0 <= provenance["by"] <= U32
    if kind == "cleanup_result":
        cleanup = value["cleanup"]
        assert cleanup["kind"] in ["released", "confirmed", "incomplete", "unverified"]
        if cleanup["kind"] == "incomplete":
            assert type(cleanup["survivors"]) is int and 0 <= cleanup["survivors"] <= U32
        if cleanup["kind"] == "unverified":
            assert cleanup["reason"] in ["namespace_unknown", "proc_filtered", "io", "root_not_observed", "observer_failed", "malformed", "scan_incomplete", "unsupported", "info_failed", "truncated", "query_failed"]
    assert len(encode(value)) <= 768


JUDGE_REASONS = ["declared_fail", "exit_unsupported", "outcome_unsupported", "points_not_enabled", "outside_authority", "report_missing", "report_not_regular", "report_unreadable", "report_too_large", "report_undecodable", "report_malformed", "report_schema", "points_invalid", "disagreement", "tout_missing", "tout_not_regular", "tout_unreadable", "tout_too_large", "signal", "exit_code", "wall_deadline", "output_budget", "memory_limit", "cpu_time_limit", "dialogue_output", "peer_allowance_expired", "invalid_input", "validation_failed"]


def session_authority(value):
    assert value["kind"] in ["passed", "rejected", "scored"]
    if value["kind"] == "rejected":
        assert value["fail"] in ["wrong_answer", "presentation_error"]
    if value["kind"] == "scored":
        session_score_pair(value)


def session_read(value):
    assert all(k in value for k in SESSION_MEMBERS)
    assert value["policy"] == "interactive_v7"
    assert value["checking"] in ["interactor", "checker", "interactor_checker"] and value["mode"] in ["relay", "direct"]
    verdict = value["verdict"]
    assert verdict["kind"] in SESSION_VERDICTS
    assert all(k in verdict for k in SESSION_VERDICTS[verdict["kind"]])
    if verdict["kind"] == "scored":
        session_score_pair(verdict)
    if "fail" in verdict:
        assert verdict["fail"] in ["wrong_answer", "presentation_error"]
    if "role" in verdict:
        assert verdict["role"] in ["interactor", "checker"]
    if verdict["kind"] == "checker_failed":
        assert verdict["class"] in ["declared_fail", "protocol_unsupported", "report_invalid", "artefact_invalid", "crashed"]
        assert verdict["reason"] in JUDGE_REASONS
    if verdict["kind"] == "unchecked":
        assert verdict["reason"] == "checking_unverified"
    decision = value["decided_by"]
    assert decision["kind"] in ["infrastructure", "decisive", "cancelled", "authority", "invariant", "transferred"]
    if decision["kind"] in ["infrastructure", "decisive", "cancelled", "authority"]:
        assert type(decision["fact"]) is int and 0 <= decision["fact"] <= U32
    elif decision["kind"] == "invariant":
        assert re.fullmatch(r"[a-z0-9_]{1,32}", decision["rule"])
    else:
        assert decision["role"] in ["solution", "checker"]
    assert len(value["facts"]) <= 17 and len(encode(value["facts"])) <= 16384
    for fact in value["facts"]:
        session_fact(fact)
    for key in ["solution_us", "interactor_us", "session_us", "peer_allowance_us", "idle_us"]:
        if key != "idle_us" or value["deadlines"][key] is not None:
            decimal(value["deadlines"][key])
    assert len(value["directions"]) <= 2
    for i, direction in enumerate(value["directions"]):
        assert direction["direction"] == ["s_to_i", "i_to_s"][i]
        for key in ["read", "forwarded", "discarded_over_cap", "delivery_incomplete"]:
            assert (direction[key] is None) == (value["mode"] == "direct")
            if direction[key] is not None:
                decimal(direction[key])
        assert direction["unread"] in ["none", "unknown"] and direction["end"] in ["eof", "sink_gone", "teardown"]
        decimal(direction["queue_bytes"])
        assert type(direction["queue_records"]) is int and 0 <= direction["queue_records"] <= U32
        assert len(encode(direction)) <= 353
    transcript = value["transcript"]
    assert (transcript["kind"] == "unavailable") == (value["mode"] == "direct")
    assert value["mode"] != "direct" or value["idle"] is None
    assert transcript["kind"] in ["complete", "gapped", "failed", "unavailable", "removed"]
    # Current writer vectors always carry the member, including null statuses.
    transcript_format = transcript["format"]
    assert transcript_format is None or type(transcript_format) is int and 0 <= transcript_format <= U32
    if transcript["kind"] in ["removed", "unavailable"]:
        assert transcript_format is None
    if transcript["kind"] in ["complete", "gapped"]:
        assert re.fullmatch(r"r[0-9]{5}/transcript", transcript["dir"])
    if transcript["kind"] == "gapped":
        assert type(transcript["gaps"]) is int and 0 <= transcript["gaps"] <= U32
        decimal(transcript["dropped_records"])
        decimal(transcript["dropped_bytes"])
    if transcript["kind"] == "failed":
        assert isinstance(transcript["error"], str)
        assert len(encode(transcript["error"])) <= 260
        decimal(transcript["at_offset"])
    for role in ["solution", "interactor"]:
        seed = value["seeds"][role]
        assert seed["kind"] in ["none", "env", "argv"]
        if seed["kind"] != "none":
            decimal(seed["value"])
    for key in ["early_reader_close", "sigpipe_normalised"]:
        assert type(value[key]) is bool
    for key in ["elapsed_us", "solution_cpu_us", "interactor_cpu_us"]:
        if key == "elapsed_us" or value["timing"][key] is not None:
            decimal(value["timing"][key])
    if value["idle"] is not None:
        idle = value["idle"]
        decimal(idle["limit_us"])
        decimal(idle["elapsed_us"])
        for key in ["read", "forwarded", "queued"]:
            assert len(idle[key]) <= 2
            for n in idle[key]:
                decimal(n)
        assert len(encode(idle)) <= 243
    assert len(encode(value)) <= 19456
    return value


def verify_sessions():
    reruns = [dict(of_job="9" * 17 + "-" + "f" * 16, of_index=U32, of_test="x" * 64, reproduced=v) for v in [None, False, True]]
    assert json.loads((ROOT / "rerun_vectors.json").read_bytes(), object_pairs_hook=unique) == reruns
    for rerun in reruns:
        session = None if rerun["reproduced"] is None else session_vectors()[0]
        rerun_read(dict(id="x" * 64, session=session, rerun=rerun))
    values = json.loads((ROOT / "session_vectors.json").read_bytes(), object_pairs_hook=unique)
    facts = json.loads((ROOT / "session_fact_vectors.json").read_bytes(), object_pairs_hook=unique)
    assert values == session_vectors() and facts == session_fact_vectors()
    assert {v["verdict"]["kind"] for v in values} == set(SESSION_VERDICTS)
    assert {v["decided_by"]["kind"] for v in values} == {"infrastructure", "decisive", "cancelled", "authority", "invariant", "transferred"}
    assert {v["kind"] for v in facts} == set(FACT_MEMBERS)
    for value in values:
        assert encode(session_read(json.loads(encode(value)))) == encode(value)
    for value in facts:
        session_fact(value)
        assert encode(json.loads(encode(value))) == encode(value)
        text = value.get("reason", {}).get("text") if value["kind"] == "not_started" else value.get("detail", {}).get("text")
        escaped = len(encode(text["text"])) - 2 if text else 0
        if text:
            assert text["truncated"] and escaped <= 256
            assert len(encode(text["text"] + "\0")) - 2 > 256
        assert len(encode(value)) - escaped <= 512
    largest = max(map(lambda f: len(encode(f)), facts))
    assert 17 * (largest + 1) + 1 <= 13074 <= 16384
    sizes = json.loads((ROOT / "session_size_vectors.json").read_bytes(), object_pairs_hook=unique)
    assert sizes == session_size_vectors()
    for value in sizes:
        assert encode(session_read(json.loads(encode(value)))) == encode(value)
        assert len(encode(value)) <= 19130 and len(encode(value["facts"])) <= 13074
    report = json.loads((ROOT / "interactive_report.json").read_bytes(), object_pairs_hook=unique)
    assert report == interactive_report_vector()
    session_read(report["tests"][0]["session"])
    session_test_fields(report["tests"][0])
    for reader, originals in [(session_read, values + sizes), (session_fact, facts)]:
        for original in originals:
            for path, invalid in object_string_vectors(original):
                try:
                    reader(invalid)
                except (AssertionError, KeyError, TypeError, ValueError):
                    pass
                else:
                    raise AssertionError(f"accepted object in place of string at {path}")
    maximum = sizes[0]
    assert maximum["transcript"]["format"] == U32
    assert len(encode(maximum["transcript"]["error"])) == 260
    # The base table reserves a full token for kind. The amendment adds
    # 32 bytes for format; its largest u32 needs only 20 bytes with the key.
    transcript_maximum = dict(maximum["transcript"], kind=TOKEN)
    legacy_transcript = dict(transcript_maximum)
    del legacy_transcript["format"]
    assert len(encode(legacy_transcript)) == 347
    assert len(encode(transcript_maximum)) - len(encode(legacy_transcript)) == 20
    assert all(len(encode(v["transcript"])) <= len(encode(transcript_maximum)) for v in sizes)
    # The session row includes the rerun value as well as the session.
    rerun_size = max(len(encode(rerun)) for rerun in reruns)
    assert rerun_size == 165
    assert 19130 + rerun_size == 19295 <= 19456
    bounds = (ROOT / "bounds.txt").read_text().splitlines()
    for name, value, total, bound in [("session facts", maximum["facts"], 13074, 16384), ("Direction", maximum["directions"][0], 353, 353), ("transcript", transcript_maximum, 347 + 32, 379), ("session", maximum, 19295, 19456)]:
        actual = len(encode(value)) + (rerun_size if name == "session" else 0)
        assert actual <= total <= bound
        row = f"{name}: {actual} <= table {total} <= bound {bound}"
        assert row in bounds, row
        print(row)
    judge_sizes = json.loads((ROOT / "batch_size_vectors.json").read_bytes())
    for binary in [False, True]:
        for validator in [False, True]:
            for judges in [1, 2]:
                value = test(signal(), None)
                index = 4 if binary else 0
                value.update(score=SCORE, session=maximum, rerun=dict(of_job="9" * 17 + "-" + "f" * 16, of_index=U32, of_test="x" * 64, reproduced=False), judges=[judge_sizes[index]] * judges, validation=judge_sizes[index + 1] if validator else None)
                t = 3584 + validator * 2560 + judges * 11264 + 19456
                assert len(encode(value)) < t
                n = min(10000, (136 * 1024 * 1024 - 163840 - t * 1000) // 11264)
                actual = len(encode(header(binary))) + n * (len(encode(entry(binary))) + 1) - 1 + 1000 * (len(encode(value)) + 1) - 1
                bound = shaped_bound(n, 1000, 0, validator, judges, True)
                assert actual <= bound and 2 * bound <= 285212672
    assert 2 * shaped_bound(8327, 1000, 0, True, 2, True, persistent=True) == 285198336
    assert 2 * shaped_bound(8328, 1000, 0, True, 2, True, persistent=True) == 285220864 > 285212672
    assert 2 * shaped_bound(8327, 1000, 28, True, 2, True, persistent=True) == 285212672
    assert 2 * shaped_bound(8327, 1000, 29, True, 2, True, persistent=True) == 285213184 > 285212672
    print("sessions: all verdicts, decisions, ten fact kinds, canonical scores and escaped text bounds")




def session_size_vectors():
    value = session_base(dict(kind="checker_failed", **{"class": "protocol_unsupported"}, role="interactor", reason="peer_allowance_expired"))
    value["checking"] = "interactor_checker"
    value["decided_by"] = dict(kind="invariant", rule="x" * 32)
    largest = max(session_fact_vectors(), key=lambda f: len(encode(f)))
    value["facts"] = [dict(largest, obs_seq=i, decision_pos=i) for i in range(17)]
    value["deadlines"] = dict(solution_us=U64, interactor_us=U64, session_us=U64, peer_allowance_us=U64, idle_us=U64)
    value["directions"] = [dict(direction=d, read=U64, forwarded=U64, discarded_over_cap=U64, delivery_incomplete=U64, unread="unknown", queue_bytes=U64, queue_records=U32, end="sink_gone") for d in ["s_to_i", "i_to_s"]]
    value["transcript"] = dict(kind="failed", format=U32, error='"' * 129, at_offset=U64)
    value["seeds"] = dict(solution=dict(kind="argv", value=U64), interactor=dict(kind="env", value=U64))
    value["timing"] = dict(elapsed_us=U64, solution_cpu_us=U64, interactor_cpu_us=U64)
    value["idle"] = dict(limit_us=U64, elapsed_us=U64, read=[U64] * 2, forwarded=[U64] * 2, queued=[U64] * 2)
    values = [value]
    for transcript in [dict(kind="complete", format=U32, dir="r99999/transcript"), dict(kind="gapped", format=U32, dir="r99999/transcript", gaps=U32, dropped_records=U64, dropped_bytes=U64), dict(kind="removed", format=None)]:
        values.append(dict(value, transcript=transcript))
    direct = dict(value, mode="direct", transcript=dict(kind="unavailable", format=None), idle=None)
    direct["directions"] = [dict(d, read=None, forwarded=None, discarded_over_cap=None, delivery_incomplete=None) for d in value["directions"]]
    values.append(direct)
    return values


def verify_persistent_report():
    report = json.loads((ROOT / "persistent_report.json").read_bytes(), object_pairs_hook=unique)
    job_report_members(report, "persistent_report.json")
    assert report["schema"] == 4 and report["target"]["check"]["interactive"]["persistent"] is True
    assert len(report["sessions"]) == 1
    session = report["sessions"][0]
    assert list(session) == ["index", "solution", "tests", "ended_by", "unconsumed"]
    assert session["tests"] == [t["id"] for t in report["tests"]]
    assert len(set(session["tests"])) == len(session["tests"])
    solution = report["executions"][session["solution"]]
    assert solution["role"] == dict(kind="session", session=session["index"]) and solution["stage"] == "run"
    total = 0
    for position, test in enumerate(report["tests"]):
        participation = test["session"]["persistent"]
        assert list(participation) == ["session", "position", "unconsumed", "s_cpu_us", "s_wall_us"]
        assert participation["session"] == session["index"] and participation["position"] == position
        assert test["solution"] == session["solution"] < test["executions"]["first"]
        total += decimal(participation["unconsumed"])
        for key in ["s_cpu_us", "s_wall_us"]:
            if participation[key] is not None: decimal(participation[key])
    assert decimal(session["unconsumed"]) == total
    assert len(encode(report)) <= shaped_bound(2, 1, 0, judges=1, interactive=True)
    legacy = json.loads((ROOT / "schema1_passing.json").read_bytes())
    assert "sessions" not in legacy
    assert all(t["session"] is None or "persistent" not in t["session"] for t in legacy["tests"])
    print("persistent report: shared solution, ordered unique membership, case deltas, schema-1 absence and reserved size")


def interactive_report_vector():
    report = json.loads((ROOT / "passing.json").read_bytes(), object_pairs_hook=unique)
    report.pop("persistence", None)
    session = session_vectors()[0]
    report["tests"][0].update(check=None, judges=[dict(role="interactor", name=None, execution=0, profile="testlib", result=dict(kind="passed"), message=None, stderr=None, report=None)], session=session)
    import copy
    report["target"] = dict(kind="program", pattern=None, name="solution", language="python", profile=None, debug=None, judge_limits=None, build_free=True, compare=None,
                            check=dict(kind="interactive", answer="file", scoring=dict(kind="pass_fail"), display="cpf",
                                       interactive=dict(checking="interactor", mode="relay", persistent=False, idle_us=None, early_reader_close=False,
                                                        interactor_allowance_us="1000000", peer_allowance_us="1000000", solution_seed="none", interactor_seed="env"), run_twice=None),
                            io=None, run_deadline=None, published_limits=None, local_limits=[])
    report["problem"]["kind"] = "interactive"
    report["tests"][0]["executions"]["count"] = 2
    report["tests"][0]["judges"][0]["execution"] = 1
    interactor = copy.deepcopy(report["executions"][0])
    interactor.update(index=1, stage="interactor", role=dict(kind="interactor", test="a"), run="r00001")
    interactor["spec"]["path"] = "r00001/spec.json"
    interactor["record"]["path"] = "r00001/record.json"
    report["executions"].append(interactor)
    report["result"]["counts"]["primary"].update(planned=2, started=2)
    report["result"]["counts"]["by_class"]["exited_zero"] = 2
    return report




def session_mapping(verdict, solution_status, scale=None, pair_skip=None, transferred=None):
    """§2.12 I1–I4, after validation; receives an already reduced verdict."""
    internal = None
    if pair_skip == "cancelled" or transferred is not None:
        kind = "cancelled"
    elif pair_skip in ["build_not_succeeded", "admission_closed", "submit_not_succeeded"]:
        kind = "not_run"
    else:
        kind = verdict["kind"]
        if kind == "rejected":
            kind = verdict["fail"]
        elif kind == "runtime_error":
            kind = "signal" if solution_status["kind"] == "signalled" else "nonzero_exit"
        elif kind == "internal_policy_error":
            kind = "internal_error"
            internal = dict(invariant="internal_policy_error", locus=dict(kind="test", test="a"))
    mapped = dict(kind=kind)
    if kind == "not_run":
        mapped["reason"] = pair_skip
    elif kind == "internal_error":
        mapped["invariant"] = "internal_policy_error"
    points = None
    if scale is not None:
        if kind == "passed":
            points = scale
        elif kind == "scored":
            points = verdict["raw"]
        elif kind in ["wrong_answer", "presentation_error", "wall_deadline", "output_budget", "memory_limit", "cpu_time_limit", "signal", "nonzero_exit", "session_limit", "idle"]:
            points = "0"
    return dict(verdict=mapped, score=points, check=None, diagnostic=False, internal=internal,
                transferred=dict(kind="transferred", role=transferred) if transferred else None)




def session_checker_coverage(fact):
    if fact["kind"] == "checker_skipped":
        assert fact["reason"] in ["not_eligible", "cancelled"]
        return dict(kind="skipped", reason=fact["reason"])
    if fact.get("role") == "checker":
        if fact["kind"] == "started":
            return dict(kind="started")
        if fact["kind"] == "not_started":
            return dict(kind="not_started", reason=fact["reason"]["kind"])
    return None



def verify_cli_judge_fingerprint():
    # Independent encoding for cli_judge_facts' build-free script checker.
    u = lambda n: n.to_bytes(8, "little")
    b = lambda text: u(len(text)) + text
    config = b'{"kind":"checker","answer":"file","scoring":{"kind":"points","scale":"100","aggregation":"sum"},"interactive":null}'
    data = b(b"cpf-fp-judge-v1") + b(config)
    data += bytes([1]) + b(b"checker") + b(b"simple") + bytes([0])
    data += u(1) + b(b"checker.sh") + b(b"exit 0\n")
    data += u(1) + b(b"checker.sh") + u(0) + u(0) + b(b"script")
    data += bytes([0, 0, 0]) + u(2) + b(b"sh") + b(b"{source}")
    data += bytes([0, 0]) + u(0) + u(0) + bytes([0, 0, 0]) + b(b"none") + bytes([0, 0])
    # No groups, catalog overrides or named checkers: no selection-dependent extension.
    expected = "5e996bb36d2abaa6678e56e54679dd5abfcc9300e986a9a20ffb1a9192a458ab"
    assert hashlib.sha256(data).hexdigest() == expected
    for platform in ["linux", "macos", "windows"]:
        fact = ROOT.parents[3] / "tests" / "fixtures" / "judge_facts" / (platform + ".toml")
        assert 'judge = "' + expected + '"' in fact.read_text()
    print("ordinary judge fingerprint: original byte/SHA-256 vector and three OS facts")


def verify_debug_report():
    report = json.loads((ROOT / "debug_report.json").read_bytes(), object_pairs_hook=unique)
    assert report["schema"] == 4 and report["target"]["profile"] == "debug"
    debug = report["target"]["debug"]
    assert list(debug) == ["unapplied_inherited_limits", "safety_deadline", "findings", "findings_dropped"]
    assert debug["unapplied_inherited_limits"] == ["address_space", "cpu_time", "deadline_s"]
    finding = debug["findings"][0]
    assert list(finding) == ["execution", "iteration", "sanitizer", "message", "location"]
    assert finding == dict(execution=0, iteration=None, sanitizer="address_sanitizer",
                           message="heap-buffer-overflow", location="main.cpp:5:2")
    assert report["executions"][finding["execution"]]["stage"] == "run"
    assert report["tests"][0]["verdict"] == dict(kind="nonzero_exit")
    maximum = dict(unapplied_inherited_limits=["address_space", "cgroup_memory", "sampled_memory", "job_commit", "cpu_time", "deadline_s"],
                   safety_deadline=False, findings=[dict(execution=U32, iteration=None,
                       sanitizer="undefined_behavior_sanitizer", message='"' * 512,
                       location='"' * 512)] * 16, findings_dropped=U32)
    assert len(encode(maximum)) <= 36 * 1024
    for binary in [False, True]:
        value = header(binary)
        value["target"]["debug"] = maximum
        assert len(encode(value)) <= 160 * 1024
    print("debug schema 4: typed finding, unchanged verdict and sixteen-finding header bound")


if __name__ == "__main__":
    verify_debug_report()
    from schema_oracle import verify as verify_schema
    verify_schema()
    from tabs_oracle import verify as verify_tabs
    verify_tabs()
    from listen_oracle import verify as verify_listen
    verify_listen()
    from cache_clear_oracle import verify as verify_cache_clear
    verify_cache_clear()
    verify()
    from transcript_oracle import verify as verify_transcripts
    verify_transcripts()
    from playback_oracle import verify as verify_playback
    verify_playback()
    from two_pass_stress_oracle import verify as verify_two_pass_stress
    verify_two_pass_stress()
    verify_two_pass_stress_bounds()
    verify_shrinking()
    verify_cli_judge_fingerprint()
    from output_only_oracle import verify as verify_output_only
    verify_output_only()
    from run_twice_oracle import verify as verify_run_twice
    verify_run_twice()
