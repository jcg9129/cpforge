"""Independent document and variant reconstructions (stdlib only).

The Rust conformance tests compare these bytes with the production encoders.
Maximal document examples populate every member and nullable branch; workspace
sized documents have no finite maximum (report §3.7.2).
"""
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).parent
U64 = str(2**64 - 1)
U32 = 2**32 - 1
JOB = "20260101000000000-0123456789abcdef"
FID = "f-0123456789abcdef0123456789abcdef-0-0"
SID = "p-20261123T101500000Z-0123456789abcdef"
TXN = "20261123101500123-0123456789abcdef"
HEX = "f" * 64


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def unique(pairs):
    value = {}
    for key, member in pairs:
        assert key not in value, key
        value[key] = member
    return value


def schema_version(kind):
    return 4 if kind in ["fetch", "job_report"] else 3 if kind in ["status", "ls"] else 2 if kind in ["search"] else 1


def document(kind, **fields):
    return dict(schema=schema_version(kind), document=kind, platform="unix", **fields)


def summary(text):
    data = text.encode()
    return dict(head=dict(utf8=text), len=str(len(data)), truncated=False,
                sha256=hashlib.sha256(data).hexdigest())


def snapshot(kind="problem"):
    return dict(id=("c"+SID[1:] if kind == "contest" else SID), kind=kind, root=dict(utf8="/archive"),
                path=("local/c/c"+SID[1:] if kind == "contest" else "local/p/"+SID), complete=True)


def documents():
    rows = {}
    rows["config_show"] = [document("config_show", config={}), document("config_show", config=dict(
        integer=str(-(2**63)), count=U32, float=dict(text="-0e0", bits="8000000000000000"),
        boolean=True, string="é\n", native=dict(bytes_b64="YQo="), array=[None, "value", {}]))]
    output = dict(test="a", path=dict(utf8="a.out"), state="captured", bytes=U64, sha256=HEX)
    rows["capture_manifest"] = [document("capture_manifest", job=JOB, outputs=[], check=dict(kind="checked"),
        sources=[], support_files=[], lists_sha256="0" * 64, roles=[]), document("capture_manifest", job=JOB,
        outputs=[output], check=dict(kind="unchecked", reasons=["shell_stage"]), sources=[dict(utf8="é")],
        support_files=[dict(bytes_b64="YQo=")], lists_sha256=HEX,
        roles=[dict(role="checker", name="special", files=[dict(utf8="checker.py")])])]
    entry = dict(name=summary(FID), state="valid", detail=None, id=FID, **{"class": "candidate_failure"},
        role="candidate", reason="wrong_answer", iteration="0", seed=U64, shape="batch",
        created_at="2026-11-23T10:15:00.000Z", binaries="all")
    invalid = dict(name=summary("bad"), state="malformed", detail="invalid manifest", **{
        k: None for k in ["id", "class", "role", "reason", "iteration", "seed", "shape", "created_at", "binaries"]})
    rows["stress_failures"] = [document("stress_failures", problem="local:p", entries=[], entries_dropped=0),
        document("stress_failures", problem="local:p", entries=[entry, invalid], entries_dropped=U32)]
    omission = dict(what="runs", count=1, bytes="7")
    external = dict(kind="program", value=summary("/bin/checker"), key="checker.program")
    def problem(full):
        return dict(problem="local:p", dir="p", decision="snapshot_only" if full else "export",
            reason="member_of_active_contest" if full else None,
            destination=dict(root=dict(utf8="/archive"), path="local/p"), cleanup="delete" if full else "keep",
            classes=[dict(**{"class": name}, files=int(name in ["metadata", "sources"] or
                (full and name in ["notes", "other"])), bytes="7" if name in ["metadata", "sources"] or
                (full and name in ["notes", "other"]) else "0", kept=name != "submit" and not (full and name == "notes"))
                for name in ["metadata", "notes", "tests:sample", "tests:stress", "tests:custom", "stress", "sources", "other", "fetch", "submit"]],
            other_files=["other.txt"] if full else [], omissions=[dict(what="notes", count=1, bytes="7")] if full else [],
            externals=[external] if full else [], selection=full, contests=["c"] if full else [],
            delete_warning=("delete removes files permanently after their last check; bytes written after that check through a file handle opened before retirement are lost." if full else None))
    rows["archive_plan"] = [document("archive_plan", plan=HEX,
        target=dict(kind="problem", identity="local:p", dir="p"), problems=[problem(full)],
        warnings=["network_root", "root_not_in_roots"] if full else []) for full in [False, True]]
    def outcome(full):
        cleanup = dict(state="incomplete", trashed=1, quarantined=1, deleted=1, snapshot_only=1,
            quarantine=TXN, unsettled=[dict(path="other.txt", reason="replaced")], unsettled_dropped=U32)
        return dict(problem="local:p", snapshot=snapshot(), reused=full, retirement="retired" if full else "exported",
            reason=None, txn=TXN if full else None, selection_cleared=full, cleanup=cleanup if full else None)
    rows["archive"] = [document("archive", plan=HEX, problems=[outcome(full)],
        contest=dict(contest="c", snapshot=snapshot("contest"), complete=True, retired=True) if full else None,
        resumed=[outcome(full)] if full else []) for full in [False, True]]
    rows["restore"] = [document("restore", snapshot=snapshot("contest" if full else "problem"),
        restored=[dict(problem="local:p", dir="p", origin="cses:1" if full else None,
                       history="restored" if full else "not_restored")], contest="c" if full else None,
        omissions=[omission] if full else [], externals=[dict(external, exists=None)] if full else [],
        findings=["dangling_references", "submit_not_restored"] if full else []) for full in [False, True]]
    return rows


def reserved_vectors():
    return [dict(kind="containment_unavailable"),
            dict(kind="supervisor_error", error="pipe_read"),
            dict(kind="supervisor_error", error="accounting"),
            dict(kind="unverified", reason="query_failed"), "process_handle"]


def prune_vectors():
    return [dict(kind="prune", job=None, detail=reason, message="test directory cleanup")
            for reason in ["test_dir_kept", "test_dir_lost"]]


def cache_vectors():
    values = []
    for hit, digest in [(None, None), (False, None), (False, "file"), (False, "tree"), (True, "file"), (True, "tree")]:
        values.append(dict(execution=None if hit else 0, build_id="b00000",
            cache=None if hit is None else dict(hit=hit, key=HEX, source_job=JOB if hit else None),
            artifact_digest=None if digest is None else dict(kind=digest, sha256="0" * 64, bytes=U64),
            output_root="builds/b00000", result=dict(kind="succeeded"),
            artifacts=[summary("program")], artifacts_dropped=0))
    return values


def stress_vectors():
    rows = []
    outcomes = [dict(kind="promoted", path=f"problems/a/stress/failures/{FID}", binaries=b)
                for b in ["all", "partial", "none"]]
    outcomes += [dict(kind="not_promoted", reason=r, path="failures/" + FID, message=None)
                 for r in ["exists", "lock_busy", "problem_changed", "path_blocked", "cross_filesystem", "unsupported", "io"]]
    outcomes += [dict(kind="not_saved", reason=r) for r in ["replay", "resources_held", "io", "retention_budget", "manifest_too_large"]]
    cases = [(saved, saved is not None and saved.get("reason") == "replay", False,
              saved is not None and saved.get("reason") == "replay") for saved in [None] + outcomes]
    cases += [(dict(kind="not_saved", reason="replay"), True, binaries, False) for binaries in [False, True]]
    for saved, replay, binaries, from_input in cases:
        failure = dict(id=FID, iteration="0", seed="7", **{"class": "candidate_failure"}, role="candidate",
            reason="wrong_answer", saved=saved, runs=[dict(role="candidate", **{"class": dict(kind="exited_zero")},
            **{"pass": None}, record=dict(digest=HEX, path="iterations/0.candidate/record.json", error=None))])
        rows.append(dict(mode="replay_binaries" if binaries else "replay" if replay else "search", shrink=None,
            effective_judge=dict(kind="compare", overrides_ignored=True, groups_applicable=False), shape="batch",
            seeds=dict(start="7", last="7"), budget=None if replay else dict(iterations="1", time_us="1000000"),
            stop=dict(reason="replay" if replay else "iterations", iteration="0"),
            iterations=dict(admitted="1", retired="1", saved=int(saved is not None and saved["kind"] != "not_saved"),
                            promoted=int(saved is not None and saved["kind"] == "promoted"), not_saved="1" if saved is not None and saved["kind"] == "not_saved" else "0"),
            over_judge=[], over_judge_runs="0", over_judge_dropped="0", runs="1", captured_bytes="0", binaries_bytes="0",
            classes=[dict(**{"class": "passed" if saved is None else "candidate_failure"}, count="1", first=dict(iteration="0", seed="7"), diagnostics=[], diagnostics_dropped=0)],
            failures=[] if saved is None else [failure],
            failures_dropped="0", timing=[dict(role="candidate", runs="1", wall_us=dict(min="2", max="2", total="2"))], replay=dict(of=FID+"-s", requested=FID, resolved=FID+"-s",
            original_class="candidate_failure", reproduced=from_input, from_input=from_input, binaries=binaries) if replay else None,
            cleanup_failed=None))
    return rows


def small_summary():
    # Construct the summary independently, without borrowing the passing fixture.
    stream = dict(observed="0", stored="0", forwarded="0", eof=False, complete=False,
                  exceeded_at=None, losses=[], file=None)
    return dict(**{"class": dict(kind="exited_zero")}, execution=dict(kind="started", status=dict(kind="exited", code=0, ntstatus=None),
        stop_trigger=None, enforced_at_us=None, violations=[], cleanup=dict(kind="confirmed"), kill_attempts=0),
        timing=dict(setup_us="1", wall_us="2", observer="polling"), deadline_us="3", stdout=stream, stderr=dict(stream),
        measurements=[], limits=[], supervisor_errors=[], notes=[], notes_dropped=0, cwd_overflow_bytes=None, cpu_limit=None)


def shrink_events():
    shrink = dict(attempts=1000, budget=dict(attempts=1000, time_us="30000000", extra_seeds=64),
        **{"from": dict(seed=U64, size=str(2**63-1), bytes=U64), "to": dict(seed="0", size="96", bytes=U64)},
        stop="attempts", elapsed_us="31000000", original=FID, saved=FID+"-s", best_attempt=999, summaries="shrink/",
        publication=dict(kind="promoted", path="problems/A/stress/failures/"+FID+"-s", binaries="all"))
    return [dict(event="shrink_started", seq="0", **{"from": shrink["from"]}, budget=shrink["budget"]),
        dict(event="shrink_attempt_started", seq="1", attempt=999, size="96", seed="0", seeds=dict(interactor=None, solution=None)),
        dict(event="shrink_run_started", seq="2", phase="shrink", attempt=999, run="999.candidate_run2", stage="run", role="candidate_run2", **{"pass": 2}, digest="0"*64),
        dict(event="shrink_run_finished", seq="3", phase="shrink", attempt=999, run="999.candidate_run2", role="candidate_run2", stage="run", **{"pass": 2}, summary=small_summary()),
        dict(event="shrink_attempt_finished", seq="4", attempt=999, **{"class": "candidate_failure"}, candidate_verdict="wrong_answer", predicate=True),
        dict(event="shrink_finished", seq="5", shrink=shrink)]


def submission_vectors():
    all_files = [dict(path=summary(f"f{i:02}.cpp"), sha256="0"*64, bytes="1") for i in range(17)]
    rows = []
    for message in [None, "publication failed"]:
        rows.append(dict(mode="stage", id=None, publication=dict(kind="not_published", reason="io", message=message),
            preparation=dict(kind="selected"), path=None, primary=None, files=all_files[:16], files_count=17,
            bytes="17", target_kind="program", files_pattern=None, inputs_sha256="0"*64, tested=False,
            tool_version=None, judge=None, submit_url=None, clipboard=dict(kind="not_requested"), test_check=None, external_dir=None))
    data = (17).to_bytes(8, "little")
    for i in range(17):
        for value in [f"f{i:02}.cpp".encode(), b"0"*64]:
            data += len(value).to_bytes(8, "little") + value
        data += (1).to_bytes(8, "little")
    clipboard = dict(kind="failed", reason="exit", message="helper failed")
    rows.append(document("submit", problem="local:p", submission=dict(target_kind="program", files_pattern=None,
        mode="source_copy", id="v-20261124T153012345Z-1a2b3c4d", publication=dict(kind="published", current=True),
        preparation=dict(kind="selected"), path=summary("/workspace/submit"), primary=None, files=all_files[:16], files_count=17,
        bytes="17", inputs_sha256=hashlib.sha256(data).hexdigest(), tested=False, tool_version=None, judge=None,
        submit_url=None, clipboard=clipboard, test_check=None, external_dir=None),
        warnings=[dict(kind="clipboard", outcome=clipboard, message="clipboard helper failed")], warnings_dropped=0))
    return rows


def fetch_limits_document():
    return document("fetch", selection=dict(kind="problem", identity="cses:1", url="https://cses.fi/problemset/task/1", members=1),
        problems=[dict(identity="cses:1", outcome="committed", failure=None,
            provenance=dict(url="https://cses.fi/problemset/task/1", final_url="https://cses.fi/problemset/task/1", fetched_at="2026-11-23T10:15:00Z", status=200, body_sha256="0"*64, from_cache=True),
            warnings=[dict(kind="limits_unparsed", ordinal=None, test=None, detail=field) for field in ["time_ms", "memory_bytes"]], findings=[], txn=TXN, placeholder=None, io=dict(input=None, output=None))],
        network=dict(wire_requests=0, connection_attempts=0, redirects=0, retries=0, revalidated=0, offline=True, elapsed_ms="0", budget_requests=200, budget_seconds=900), cancelled=False)


def fixtures():
    rows = {kind+"_documents.json": values for kind, values in documents().items()}
    rows.update({"reserved_vectors.json": reserved_vectors(), "prune_vectors.json": prune_vectors(),
                 "cache_vectors.json": cache_vectors(), "stress_vectors.json": stress_vectors(),
                 "shrink_events.json": shrink_events(), "submission_variants.json": submission_vectors(),
                 "fetch_limits_unparsed.json": fetch_limits_document()})
    return rows


def verify():
    for name, expected in fixtures().items():
        raw = (ROOT / name).read_bytes()
        actual = json.loads(raw, object_pairs_hook=unique)
        assert actual == expected, name
        # Reconstructing every member also checks canonical order, rather than
        # merely dumping the object returned by json.loads.
        assert encode(expected) == raw, name
        reconstructed = json.loads(encode(expected), object_pairs_hook=unique)
        assert reconstructed == expected
    for value in reserved_vectors() + prune_vectors():
        assert len(encode(value)) <= 768
    assert all(len(encode(v)) <= 7176 for v in cache_vectors())
    assert all(len(encode(v)) <= 704 * 1024 for v in stress_vectors())
    assert all(len(encode(v)) <= 9216 for v in shrink_events())
    for value in submission_vectors():
        submission = value["submission"] if "submission" in value else value
        assert len(submission["files"]) == min(16, submission["files_count"])
        assert submission["files_count"] == 17 and "files_dropped" not in submission
        assert len(encode(submission)) <= 20 * 1024
    for row in stress_vectors():
        for failure in row["failures"]:
            assert "original" not in failure
            assert failure["saved"].get("reason") != "cap"
    print("schema documents: six minimal/maximal pairs; reservations, prune, cache provenance, 15 save outcomes, replay, six shrink events")


if __name__ == "__main__":
    verify()
