"""Offline checks: no binary builds, site requests, or GitHub writes."""

import hashlib
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import live_smoke as smoke

TIME = "2026-11-23T10:15:00Z"
TXN = "20261123101500123-0123456789abcdef"


def record(problem, **overrides):
    return {"time": 123, "host": problem.host, "path": "/task", "status": 200,
            "wire_bytes": 12, "connection_attempts": 1, "hop": 0, "retry": 0, **overrides}


def document(problem, wire_count=1):
    return {"schema": 4, "document": "fetch", "platform": "unix", "cancelled": False,
            "selection": {"kind": "problem", "identity": problem.identity,
                          "url": problem.url, "members": 1},
            "network": {"wire_requests": wire_count, "connection_attempts": wire_count,
                        "redirects": max(wire_count - 1, 0), "retries": 0, "revalidated": 0,
                        "offline": False, "elapsed_ms": "0", "budget_requests": 200, "budget_seconds": 900},
            "problems": [{"identity": problem.identity, "outcome": "committed", "failure": None,
                          "warnings": [{"kind": "no_samples", "ordinal": None, "test": None, "detail": None}]
                          if problem.identity.startswith("projecteuler:") else [], "findings": [], "txn": TXN,
                          "provenance": {"url": problem.metadata_url, "final_url": problem.metadata_url,
                                         "status": problem.success_status, "fetched_at": TIME,
                                         "body_sha256": hashlib.sha256(b"synthetic page\n").hexdigest(),
                                         "from_cache": False}}]}


def failed_document(problem, site_class, reason=None, wire_count=1):
    doc = document(problem, wire_count)
    doc["problems"][0].update(
        outcome="failed", provenance=None, txn=None,
        failure={"class": site_class, "reason": reason, "http_status": None,
                 "retry_at": "2026-11-23T10:16:00Z" if site_class == "rate_limited" else None},
    )
    return doc


def write_samples(workspace, problem):
    directory = workspace / "problems" / problem.identity.replace(":", "-")
    (directory / "tests").mkdir(parents=True)
    if problem.identity.startswith("projecteuler:"):
        (directory / "problem.toml").write_text(
            f'schema=1\n[problem]\nid="{problem.identity}"\nkind="output_only"\n', encoding="utf-8")
        (directory / "tests.toml").write_text(
            f'schema=1\n[fetch]\ntxn="{TXN}"\nupstream_samples=0\nmax_ordinal=0\n', encoding="utf-8")
        return directory
    if problem.adapter == "ojuz":
        (directory / "problem.toml").write_text(
            'schema=1\n[problem]\nkind="batch"\ntitle="Invented Lamps"\n', encoding="utf-8")
    input_hash = hashlib.sha256(b"1\n").hexdigest()
    answer_hash = hashlib.sha256(b"2\n").hexdigest()
    (directory / "tests.toml").write_text(
        f'schema=1\n[fetch]\ntxn="{TXN}"\nupstream_samples=1\nmax_ordinal=1\n'
        '[[test]]\nid="sample-1"\norigin="sample"\nenabled=true\n'
        'input="tests/1.in"\nanswer="tests/1.ans"\n'
        f'download={{input_sha256="{input_hash}", '
        f'answer_sha256="{answer_hash}", '
        f'ordinal=1, fetched_at="{TIME}", txn="{TXN}"}}\n', encoding="utf-8")
    (directory / "tests" / "1.in").write_bytes(b"1\n")
    (directory / "tests" / "1.ans").write_bytes(b"2\n")
    return directory


def completed(doc, code=0):
    return subprocess.CompletedProcess([], code, json.dumps(doc), "")


class CountingTests(unittest.TestCase):
    def test_mcpt_is_excluded_from_unattended_smoke(self):
        self.assertNotIn("mcpt", {p.adapter for p in smoke.PROBLEMS})
        self.assertNotIn("mcpt.ca", {host for p in smoke.PROBLEMS for host in p.wire_hosts})
        for week in (1, 2, 3):
            self.assertNotIn("mcpt", {p.adapter for p in smoke.select_problems(week=week)})
            self.assertLessEqual(sum(p.max_requests for p in smoke.select_problems(week=week)), 24)

    def read(self, lines):
        with tempfile.TemporaryDirectory(prefix="cpf-smoke-test-") as temporary:
            path = Path(temporary) / "wire.jsonl"
            path.write_text("".join(f"{json.dumps(line)}\n" for line in lines), encoding="utf-8")
            counts = smoke.read_log(path)
            smoke.check_budget(counts)
            return counts

    def test_counts_every_redirect_retry_and_conditional_record_once(self):
        problem = smoke.PROBLEMS[0]
        counts = self.read([record(problem, status=302), record(problem, hop=1, status=503),
                            record(problem, hop=1, retry=1), record(problem, status=304)])
        self.assertEqual(counts, {problem.host: 4})
        self.assertEqual(len({host for p in smoke.PROBLEMS for host in p.wire_hosts}), 44)
        self.assertIn("acmicpc.net", {p.host for p in smoke.PROBLEMS})
        self.assertIn("www.spoj.com", {p.host for p in smoke.PROBLEMS})
        for adapter, host in [("jutge", "jutge.org"), ("koistudy", "koistudy.net"), ("quera", "quera.org"), ("algotester", "algotester.com"), ("dotcpp", "www.dotcpp.com"), ("nthu", "acm.cs.nthu.edu.tw"), ("ecnu", "acm.ecnu.edu.cn"), ("aceptaelreto", "aceptaelreto.com"), ("infoarena", "infoarena.ro"), ("ntucpc", "oj.ntucpc.org"), ("nzoi", "train.nzoi.org.nz"), ("poj", "poj.org"), ("laptrinhonline", "laptrinhonline.club"), ("husc", "coder.husc.edu.vn"), ("acmp", "acmp.ru"), ("tioj", "tioj.ck.tp.edu.tw"), ("codechef", "www.codechef.com"), ("zerojudge", "zerojudge.tw"), ("informatics", "informatics.msk.ru")]:
            problem = next(p for p in smoke.PROBLEMS if p.adapter == adapter)
            self.assertEqual(problem.wire_hosts, (host,))
            self.assertEqual(problem.max_requests, 1)
        hackerearth = next(p for p in smoke.PROBLEMS if p.adapter == "hackerearth")
        self.assertEqual(hackerearth.wire_hosts, ("www.hackerearth.com",))
        self.assertEqual(hackerearth.max_requests, 2)
        eolymp = next(p for p in smoke.PROBLEMS if p.adapter == "eolymp")
        self.assertEqual(eolymp.wire_hosts, ("eolymp.com", "eolympusercontent.com"))
        self.assertEqual(eolymp.max_requests, 3)
        ojuz = next(p for p in smoke.PROBLEMS if p.adapter == "ojuz")
        self.assertEqual(ojuz.wire_hosts, ("oj.uz", "static.oj.uz"))
        self.assertEqual(ojuz.max_requests, 2)

    def test_full_corpus_exceeds_bound_and_rotation_counts_all_assets(self):
        for examples, total in [(1, 56), (2, 58)]:
            lines = []
            for problem in smoke.PROBLEMS:
                count = 3 + 2 * examples if problem.adapter == "librarychecker" else problem.max_requests
                lines.extend(record(problem) for _ in range(count))
            self.assertEqual(len(lines), total)
            with self.assertRaises(smoke.SmokeFailure) as error:
                self.read(lines)
            self.assertEqual(error.exception.classification, "request_budget")
        for week in range(1, 54):
            selected = smoke.select_problems(week=week)
            self.assertTrue(selected)
            self.assertLess(len(selected), len(smoke.PROBLEMS))
            self.assertLessEqual(sum(p.max_requests for p in selected), 24)
            self.assertEqual(selected, smoke.select_problems(week=week))
        self.assertEqual(set(smoke.select_problems(week=1)) | set(smoke.select_problems(week=2)) | set(smoke.select_problems(week=3)), set(smoke.PROBLEMS))

    def test_three_week_rotation_covers_year_boundaries_within_five_runs(self):
        expected = set(smoke.PROBLEMS)
        for weeks_in_year in [52, 53]:
            weeks = list(range(weeks_in_year - 4, weeks_in_year + 1)) + list(range(1, 6))
            for start in range(len(weeks) - 4):
                covered = set()
                for week in weeks[start:start + 5]:
                    covered.update(smoke.select_problems(week=week))
                self.assertEqual(covered, expected)
        for start in range(1, 52):
            covered = set()
            for week in range(start, start + 3):
                covered.update(smoke.select_problems(week=week))
            self.assertEqual(covered, expected)

    def test_rotation_uses_utc_iso_week_and_manual_override_is_validated(self):
        with patch.object(smoke, "datetime") as clock:
            clock.now.return_value.isocalendar.return_value.week = 53
            self.assertEqual(smoke.select_problems(), smoke.select_problems(week=53))
            clock.now.assert_called_once_with(smoke.timezone.utc)
        selected = smoke.select_problems("boj,librarychecker,qoj,uoj,ucup,aoj,szkopul")
        self.assertEqual(sum(p.max_requests for p in selected), 21)
        self.assertEqual([p.adapter for p in selected], ["boj", "librarychecker", "qoj", "uoj", "ucup", "aoj", "szkopul"])
        for invalid in ["", "unknown", "boj,boj", "boj,", ",boj", ",".join(p.adapter for p in smoke.PROBLEMS)]:
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                smoke.select_problems(invalid)

    def test_budget_boundary_is_24_including_failed_wire_requests(self):
        lines = [record(smoke.PROBLEMS[0], status=None, retry=1)] * 24
        self.assertEqual(self.read(lines).total(), 24)
        with self.assertRaises(smoke.SmokeFailure) as error:
            self.read(lines + [record(smoke.PROBLEMS[1])])
        self.assertEqual(error.exception.classification, "request_budget")

    def test_empty_log_is_not_a_live_pass(self):
        self.assertEqual(self.read([]).total(), 0)

    def test_malformed_or_incomplete_logs_fail_closed(self):
        for invalid in ({}, None, [], record(smoke.PROBLEMS[0], host="other.example"),
                        record(smoke.PROBLEMS[0], connection_attempts=0)):
            with self.subTest(invalid=invalid), self.assertRaises(smoke.SmokeFailure) as error:
                self.read([invalid])
            self.assertEqual(error.exception.classification, "workflow_failure")


class FetchTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="cpf-smoke-test-")
        self.addCleanup(self.temporary.cleanup)
        self.workspace = Path(self.temporary.name)
        self.problem = smoke.PROBLEMS[0]
        self.directory = write_samples(self.workspace, self.problem)

    def verify(self, doc, count=1, code=0):
        return smoke.verify_fetch(self.problem, completed(doc, code), self.workspace, count)

    def expect_class(self, doc, classification, count=1, code=0):
        with self.assertRaises(smoke.SmokeFailure) as error:
            self.verify(doc, count, code)
        self.assertEqual(error.exception.classification, classification)

    def test_recognized_page_with_readable_pairs_passes(self):
        self.assertEqual(self.verify(document(self.problem)), 1)

    def test_fetch_versions(self):
        for version in [2, 3, 4]:
            with self.subTest(version=version):
                doc = document(self.problem)
                doc["schema"] = version
                self.assertEqual(self.verify(doc), 1)
        for version in [1, 5]:
            with self.subTest(version=version):
                doc = document(self.problem)
                doc["schema"] = version
                self.expect_class(doc, "workflow_failure")

    def test_loj_requires_post_success_status_and_api_provenance(self):
        self.problem = next(p for p in smoke.PROBLEMS if p.identity.startswith("loj:"))
        write_samples(self.workspace, self.problem)
        self.assertEqual(self.verify(document(self.problem)), 1)
        doc = document(self.problem)
        doc["problems"][0]["provenance"]["status"] = 200
        self.expect_class(doc, "unrecognized_page")
        doc = document(self.problem)
        doc["problems"][0]["provenance"]["url"] = self.problem.url
        self.expect_class(doc, "unrecognized_page")

    def test_projecteuler_requires_answer_only_metadata_and_zero_samples(self):
        self.problem = next(p for p in smoke.PROBLEMS if p.identity.startswith("projecteuler:"))
        directory = write_samples(self.workspace, self.problem)
        self.assertEqual(self.verify(document(self.problem)), 0)
        doc = document(self.problem)
        doc["problems"][0]["warnings"] = []
        self.expect_class(doc, "parser_failure")
        (directory / "problem.toml").write_text('schema=1\n[problem]\nkind="batch"\n', encoding="utf-8")
        self.expect_class(document(self.problem), "parser_failure")

    def test_site_failure_classes(self):
        expected = {"network": "site_unreachable", "challenge": "site_unreachable",
                    "rate_limited": "site_unreachable", "auth_required": "site_unreachable",
                    "not_found": "site_unreachable", "not_available": "site_unreachable",
                    "unrecognized": "unrecognized_page", "unsupported": "unrecognized_page",
                    "parser_failure": "parser_failure", "unknown": "workflow_failure"}
        for site_class, classification in expected.items():
            doc = failed_document(self.problem, site_class)
            self.expect_class(doc, classification, code=12)

    def test_ojuz_allows_metadata_only_and_grader_archives(self):
        self.problem = next(p for p in smoke.PROBLEMS if p.adapter == "ojuz")
        directory = write_samples(self.workspace, self.problem)
        (directory / "problem.toml").write_text(
            'schema=1\n[problem]\nkind="batch"\ntitle="Invented Lamps"\n', encoding="utf-8")
        self.assertEqual(self.verify(document(self.problem)), 1)
        (directory / "tests.toml").write_text(
            f'schema=1\n[fetch]\ntxn="{TXN}"\nupstream_samples=0\nmax_ordinal=0\n', encoding="utf-8")
        doc = document(self.problem)
        doc["problems"][0]["warnings"] = [{"kind": "grader_task"}, {"kind": "no_samples"}]
        self.assertEqual(self.verify(doc), 0)
        doc["problems"][0]["attachment"] = "attachments.zip"
        self.expect_class(doc, "parser_failure")
        (directory / "attachments.zip").write_bytes(b"invented grader archive")
        self.assertEqual(self.verify(doc), 0)

    def test_missing_answer_is_parser_failure(self):
        (self.directory / "tests" / "1.ans").unlink()
        self.expect_class(document(self.problem), "parser_failure")

    def test_changed_sample_bytes_cannot_pass_as_a_fresh_download(self):
        (self.directory / "tests" / "1.ans").write_bytes(b"changed\n")
        self.expect_class(document(self.problem), "parser_failure")

    def test_zero_samples_warning_and_empty_catalog_are_parser_failures(self):
        doc = document(self.problem)
        doc["problems"][0]["warnings"] = [{"kind": "no_samples"}]
        self.expect_class(doc, "parser_failure")
        (self.directory / "tests.toml").write_text("schema=1\n", encoding="utf-8")
        self.expect_class(document(self.problem), "parser_failure")

    def test_foreign_identity_is_unrecognized(self):
        doc = document(self.problem)
        doc["problems"][0]["identity"] = "atcoder:another_task"
        self.expect_class(doc, "unrecognized_page")

    def test_cached_result_or_missing_live_request_cannot_pass(self):
        doc = document(self.problem)
        doc["problems"][0]["provenance"]["from_cache"] = True
        self.expect_class(doc, "unrecognized_page")
        self.expect_class(document(self.problem, 0), "workflow_failure", count=0)
        self.expect_class(document(self.problem, 2), "workflow_failure", count=1)

    def test_success_exit_with_unrecognized_document_cannot_pass(self):
        self.expect_class({"schema": 1, "document": "error"}, "workflow_failure")

    def test_log_io_failure_is_a_workflow_failure(self):
        doc = failed_document(self.problem, "network", "http_log", wire_count=0)
        self.expect_class(doc, "workflow_failure", code=12)


class RunTests(unittest.TestCase):
    def runner(self, command, *, cwd, env, **kwargs):
        self.assertEqual(command[-1], "--json")
        self.assertEqual(command[3], "fetch")
        self.assertNotIn("CPF_HTTP_REPLAY", env)
        self.assertNotIn("CPF_STORAGE_CRASH_AT", env)
        self.assertNotIn("--offline", command)
        self.assertTrue(1 <= int(env["CPF_HTTP_SMOKE_BUDGET"]) <= 24)
        self.assertTrue(Path(env["CPF_CACHE_DIR"]).is_absolute())
        problem = next(problem for problem in smoke.PROBLEMS if problem.url == command[4])
        write_samples(cwd, problem)
        with Path(env["CPF_HTTP_LOG"]).open("a", encoding="utf-8") as log:
            log.write(json.dumps(record(problem, status=problem.success_status)) + "\n")
        self.workspaces.append(cwd)
        return completed(document(problem, 1))

    def test_whole_run_is_fresh_counts_all_hosts_and_cleans_up(self):
        self.workspaces = []
        with patch.dict("os.environ", {"CPF_HTTP_REPLAY": "forbidden", "CPF_STORAGE_CRASH_AT": "forbidden"}):
            result = smoke.run_smoke(Path("/unused/cpf"), runner=self.runner, week=1)
        self.assertEqual(result["classes"], [])
        self.assertEqual(result["wire_requests"], len(smoke.select_problems(week=1)))
        self.assertEqual(len(result["problems"]), len(smoke.select_problems(week=1)))
        self.assertTrue(all(not path.exists() for path in self.workspaces))

    def test_rotation_with_all_asset_downloads_stays_within_bound(self):
        def assets(command, *, cwd, env, **kwargs):
            problem = next(p for p in smoke.PROBLEMS if p.url == command[4])
            count = problem.max_requests
            self.assertGreaterEqual(int(env["CPF_HTTP_SMOKE_BUDGET"]), count)
            write_samples(cwd, problem)
            with Path(env["CPF_HTTP_LOG"]).open("a", encoding="utf-8") as log:
                for index in range(count):
                    host = problem.host if index == 0 else problem.wire_hosts[-1]
                    log.write(json.dumps(record(problem, host=host, status=problem.success_status)) + "\n")
            return completed(document(problem, count))

        for week in [1, 2, 3]:
            with self.subTest(week=week):
                result = smoke.run_smoke(Path("/unused/cpf"), runner=assets, week=week)
                selected = smoke.select_problems(week=week)
                self.assertEqual(result["classes"], [])
                self.assertEqual(result["wire_requests"], sum(p.max_requests for p in selected))
                self.assertLessEqual(result["wire_requests"], 24)
                self.assertEqual([p["identity"] for p in result["problems"]], [p.identity for p in selected])

    def test_all_adapters_are_attempted_after_site_failure(self):
        attempted = []

        def fail(command, **kwargs):
            problem = next(p for p in smoke.PROBLEMS if p.url == command[4])
            attempted.append(problem)
            doc = failed_document(problem, "network", "dns", wire_count=0)
            return completed(doc, 12)

        result = smoke.run_smoke(Path("/unused/cpf"), runner=fail, week=1)
        self.assertEqual(attempted, list(smoke.select_problems(week=1)))
        self.assertEqual(result["classes"], ["site_unreachable"])

    def test_manual_override_runs_only_requested_adapters(self):
        self.workspaces = []
        result = smoke.run_smoke(Path("/unused/cpf"), runner=self.runner, adapters="boj,aoj")
        self.assertEqual(result["classes"], [])
        self.assertEqual([p["identity"] for p in result["problems"]], ["boj:1000", "aoj:ITP1_2_A"])

    def test_retries_consume_reservation_and_stop_before_next_adapter(self):
        attempts = []

        def retries(command, *, env, **kwargs):
            problem = next(p for p in smoke.PROBLEMS if p.url == command[4])
            attempts.append(problem.adapter)
            count = int(env["CPF_HTTP_SMOKE_BUDGET"])
            with Path(env["CPF_HTTP_LOG"]).open("a", encoding="utf-8") as log:
                log.write((json.dumps(record(problem, status=503, retry=1)) + "\n") * count)
            return completed(failed_document(problem, "network", "budget", wire_count=count), 12)

        result = smoke.run_smoke(Path("/unused/cpf"), runner=retries, adapters="boj,aoj")
        self.assertEqual(attempts, ["boj"])
        self.assertEqual(result["classes"], ["request_budget"])
        self.assertEqual(result["wire_requests"], 24)

    def test_untrusted_accounting_stops_before_another_adapter(self):
        for reason in ["http_log", "invalid_json"]:
            attempts = []

            def fail(command, **kwargs):
                attempts.append(command[4])
                if reason == "invalid_json":
                    return subprocess.CompletedProcess([], 12, "invalid", "")
                problem = next(p for p in smoke.PROBLEMS if p.url == command[4])
                return completed(failed_document(problem, "network", reason, wire_count=0), 12)

            result = smoke.run_smoke(Path("/unused/cpf"), runner=fail, adapters="boj,aoj")
            self.assertEqual(len(attempts), 1)
            self.assertEqual(result["classes"], ["workflow_failure"])

    def test_over_budget_log_stops_before_second_adapter(self):
        def over_budget(command, *, env, **kwargs):
            with Path(env["CPF_HTTP_LOG"]).open("a", encoding="utf-8") as log:
                log.write((json.dumps(record(smoke.PROBLEMS[0])) + "\n") * 25)
            return completed(document(smoke.PROBLEMS[0], 25))

        result = smoke.run_smoke(Path("/unused/cpf"), runner=over_budget)
        self.assertEqual(result["classes"], ["request_budget"])
        self.assertEqual(result["wire_requests"], 25)


class IssueTests(unittest.TestCase):
    def test_create_or_comment_deduplicates_by_class_title_prefix(self):
        calls = []

        def gh(command, **kwargs):
            calls.append((command, kwargs))
            output = ""
            if command[1:3] == ["label", "list"]:
                output = ""
            elif command[1:3] == ["issue", "list"]:
                output = json.dumps([
                    {"number": 8, "title": "[live-smoke] site_unreachable: previous failure"},
                    {"number": 9, "title": "[live-smoke] parser_failure_extra: unrelated"},
                ])
            return subprocess.CompletedProcess(command, 0, output, "")

        smoke.report_issues(["parser_failure", "site_unreachable", "site_unreachable"],
                            "https://example.invalid/actions/runs/1", runner=gh)
        commands = [command for command, kwargs in calls]
        self.assertEqual(sum(command[1:3] == ["issue", "create"] for command in commands), 1)
        self.assertEqual(sum(command[1:3] == ["issue", "comment"] for command in commands), 1)
        self.assertIn(["gh", "issue", "comment", "8", "--body-file", "-"], commands)
        self.assertEqual(sum(command[1:3] == ["label", "create"] for command in commands), 1)
        for command, kwargs in calls:
            if command[1:3] in (["issue", "create"], ["issue", "comment"]):
                self.assertIn("\n\nRun and diagnostics: https://example.invalid/", kwargs["input"])
                self.assertTrue(kwargs["check"])

    def test_unknown_failure_class_cannot_create_an_issue(self):
        with self.assertRaises(ValueError):
            smoke.report_issues(["invalid"], "https://example.invalid", runner=None)


if __name__ == "__main__":
    unittest.main()
