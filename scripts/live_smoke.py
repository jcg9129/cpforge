#!/usr/bin/env python3
"""Advisory live fetches. Only the `run` command contacts the problem sites."""

import argparse
from collections import Counter
from dataclasses import dataclass
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib


@dataclass(frozen=True)
class Problem:
    identity: str
    url: str
    host: str

    @property
    def adapter(self):
        return self.identity.split(":", 1)[0]

    @property
    def max_requests(self):
        # Fixed aplusb currently has two example pairs: metadata + info +
        # checker + two raw assets per pair. The dispatcher also enforces
        # the remaining global ceiling if live metadata or retries add work.
        return {"librarychecker": 3 + 2 * 2, "qoj": 3, "uoj": 3,
                "ucup": 3, "aoj": 2, "szkopul": 2, "eolymp": 3, "ojuz": 2, "hackerearth": 2}.get(self.adapter, 1)

    @property
    def wire_hosts(self):
        if self.identity.startswith("librarychecker:"):
            return (self.host, "storage.googleapis.com")
        if self.identity.startswith("ojuz:"):
            return (self.host, "static.oj.uz")
        if self.identity.startswith("eolymp:"):
            return (self.host, "eolympusercontent.com")
        if self.identity.startswith("aoj:"):
            return (self.host, "judgedat.u-aizu.ac.jp")
        return (self.host,)

    @property
    def success_status(self):
        return 201 if self.identity.startswith("loj:") else 200

    @property
    def metadata_url(self):
        if self.identity.startswith("librarychecker:"):
            return "https://v3.api.judge.yosupo.jp/problems/" + self.identity.split(":")[1]
        if self.identity.startswith("loj:"):
            return "https://api.loj.ac/api/problem/getProblem"
        if self.identity.startswith("aoj:"):
            return "https://judgeapi.u-aizu.ac.jp/resources/descriptions/en/" + self.identity.split(":")[1]
        return self.url


# Keep the fixed, long-lived problems in this one place: Product (2018) and
# Weird Algorithm (the first CSES introductory task), Hello World, yukicoder No.1,
# Acepta el Reto 100 (single Spanish statement), DMOJ A + B, laptrinhonline tichpxmst (a DMOJ instance), HUSC free002 (fl theme), POJ A + B (plain HTTP), Timus A + B, Universal Cup Acrobats, QOJ and UOJ No.1 (sample archives),
# Library Checker A + B (API and bucket), Project Euler problem 1
# (answer-only, no samples), LibreOJ A + B (read-only POST),
# USACO stdin/stdout contest problem 1444, AOJ Comparison (description and samples APIs),
# Quera 3405 (Next.js Markdown samples), Luogu P1001 (embedded JSON samples), Szkopuł Narciarze (inline HTML),
# Baekjoon A+B, SPOJ Life, the Universe, and Everything, Eolymp No.1,
# oj.uz APIO 2014 Palindrome (PDF metadata, optional sample ZIP),
# NTHUOJ 15115, NTUCPC 1001, TIOJ 1001, NZOI Training 1040, CodeChef FLOW001 (PRACTICE API), and ZeroJudge a001 (JSON API).
# Algotester 40500 (English archive page), Informatics 1 (public JSON API).
# Jutge P10047 (classic pandoc statement, English translation).
# MCPT is intentionally excluded: mcpt.ca robots.txt asks AI crawlers not to fetch.
# Rotate over three UTC ISO weeks (forty-four wire hosts).
# Three groups keep every reservation within the 24-request ceiling.
PROBLEMS = (
    Problem("atcoder:abc086_a", "https://atcoder.jp/contests/abc086/tasks/abc086_a", "atcoder.jp"),
    Problem("cses:1068", "https://cses.fi/problemset/task/1068", "cses.fi"),
    Problem("kattis:hello", "https://open.kattis.com/problems/hello", "open.kattis.com"),
    Problem("yukicoder:1", "https://yukicoder.me/problems/no/1", "yukicoder.me"),
    Problem("dmoj:aplusb", "https://dmoj.ca/problem/aplusb", "dmoj.ca"),
    Problem("acmp:1", "https://acmp.ru/index.asp?main=task&id_task=1", "acmp.ru"),
    Problem("aceptaelreto:100", "https://aceptaelreto.com/problem/statement.php?id=100", "aceptaelreto.com"),
    Problem("ecnu:1", "https://acm.ecnu.edu.cn/problem/1/", "acm.ecnu.edu.cn"),
    Problem("koistudy:1", "https://koistudy.net/prob_page?NO=1", "koistudy.net"),
    Problem("dotcpp:1000", "https://www.dotcpp.com/oj/problem1000.html", "www.dotcpp.com"),
    Problem("infoarena:adunare", "https://infoarena.ro/problema/adunare", "infoarena.ro"),
    Problem("algotester:40500", "https://algotester.com/en/ArchiveProblem/DisplayWithFile/40500", "algotester.com"),
    Problem("hackerearth:toggle-string", "https://www.hackerearth.com/problem/algorithm/toggle-string/", "www.hackerearth.com"),
    Problem("poj:1000", "http://poj.org/problem?id=1000", "poj.org"),
    Problem("nzoi:1040", "https://train.nzoi.org.nz/problems/1040", "train.nzoi.org.nz"),
    Problem("timus:1000", "https://acm.timus.ru/problem.aspx?space=1&num=1000", "acm.timus.ru"),
    Problem("ucup:28900", "https://contest.ucup.ac/contest/4937/problem/28900", "contest.ucup.ac"),
    Problem("qoj:1", "https://qoj.ac/problem/1", "qoj.ac"),
    Problem("uoj:1", "https://uoj.ac/problem/1", "uoj.ac"),
    Problem("librarychecker:aplusb", "https://judge.yosupo.jp/problem/aplusb", "v3.api.judge.yosupo.jp"),
    Problem("projecteuler:1", "https://projecteuler.net/problem=1", "projecteuler.net"),
    Problem("loj:1", "https://loj.ac/p/1", "api.loj.ac"),
    Problem("usaco:1444", "https://usaco.org/index.php?page=viewproblem2&cpid=1444", "usaco.org"),
    Problem("luogu:P1001", "https://www.luogu.com.cn/problem/P1001", "www.luogu.com.cn"),
    Problem("aoj:ITP1_2_A", "https://onlinejudge.u-aizu.ac.jp/problems/ITP1_2_A", "judgeapi.u-aizu.ac.jp"),
    Problem("szkopul:Yb04CMWb5dkJbro4Hhmexx_E", "https://szkopul.edu.pl/problemset/problem/Yb04CMWb5dkJbro4Hhmexx_E/site/?key=statement", "szkopul.edu.pl"),
    Problem("spoj:TEST", "https://www.spoj.com/problems/TEST/", "www.spoj.com"),
    Problem("boj:1000", "https://acmicpc.net/problem/1000", "acmicpc.net"),
    Problem("ojuz:APIO14_palindrome", "https://oj.uz/problem/view/APIO14_palindrome", "oj.uz"),
    Problem("tioj:1001", "https://tioj.ck.tp.edu.tw/problems/1001", "tioj.ck.tp.edu.tw"),
    Problem("codechef:FLOW001", "https://www.codechef.com/problems/FLOW001", "www.codechef.com"),
    Problem("informatics:1", "https://informatics.msk.ru/mod/statements/view.php?chapterid=1", "informatics.msk.ru"),
    Problem("zerojudge:a001", "https://zerojudge.tw/ShowProblem?problemid=a001", "zerojudge.tw"),
    Problem("eolymp:1", "https://eolymp.com/problems/1", "eolymp.com"),
    Problem("nthu:15115", "https://acm.cs.nthu.edu.tw/problem/15115/", "acm.cs.nthu.edu.tw"),
    Problem("ntucpc:1001", "https://oj.ntucpc.org/problems/1001", "oj.ntucpc.org"),
    Problem("husc:free002", "https://coder.husc.edu.vn/problem/free002", "coder.husc.edu.vn"),
    Problem("laptrinhonline:tichpxmst", "https://laptrinhonline.club/problem/tichpxmst", "laptrinhonline.club"),
    Problem("jutge:P10047", "https://jutge.org/problems/P10047_en", "jutge.org"),
    Problem("quera:3405", "https://quera.org/problemset/3405", "quera.org"),
)
REQUEST_BUDGET = 24
CLASSES = {
    "site_unreachable": "site unavailable, blocked, or network failure",
    "unrecognized_page": "page identity or markup no longer recognized",
    "parser_failure": "recognized problem has missing or inconsistent samples",
    "request_budget": "24-request budget exhausted",
    "workflow_failure": "workflow or diagnostic validation failed",
}


class SmokeFailure(Exception):
    def __init__(self, classification, detail):
        super().__init__(detail)
        self.classification = classification


def read_log(path):
    """Count records, never logical requests or a sum of hop/retry counters."""
    counts = Counter()
    if not path.exists():
        raise SmokeFailure("workflow_failure", "transport log is missing")
    for line in path.read_text(encoding="utf-8").splitlines():
        try:
            record = json.loads(line)
            assert record["host"] in {host for problem in PROBLEMS for host in problem.wire_hosts}
            assert isinstance(record["path"], str) and record["path"].startswith("/")
            assert record["status"] is None or (
                type(record["status"]) is int and 100 <= record["status"] <= 599
            )
            for key in ("time", "wire_bytes", "connection_attempts", "hop", "retry"):
                assert type(record[key]) is int and record[key] >= 0
            assert record["connection_attempts"] >= 1
        except (ValueError, KeyError, TypeError, AssertionError) as error:
            raise SmokeFailure("workflow_failure", "invalid transport log record") from error
        counts[record["host"]] += 1
    return counts


def check_budget(counts):
    if counts.total() > REQUEST_BUDGET:
        raise SmokeFailure("request_budget", f"transport log has {counts.total()} wire requests")


def classify(failure):
    site_class = failure.get("class")
    if site_class == "network" and failure.get("reason") == "budget":
        return "request_budget"
    if site_class == "network" and failure.get("reason") == "http_log":
        return "workflow_failure"
    if site_class == "parser_failure":
        return "parser_failure"
    if site_class in {"unrecognized", "unsupported"}:
        return "unrecognized_page"
    if site_class in {"network", "auth_required", "challenge", "rate_limited",
                      "not_found", "not_available"}:
        return "site_unreachable"
    return "workflow_failure"


def verify_fetch(problem, completed, workspace, wire_count):
    try:
        doc = json.loads(completed.stdout)
    except ValueError as error:
        raise SmokeFailure("workflow_failure", "cpf did not emit JSON") from error
    if doc.get("document") == "error":
        raise SmokeFailure("workflow_failure", "cpf refused the smoke invocation")
    if doc.get("schema") not in [2, 3, 4] or doc.get("document") != "fetch":
        raise SmokeFailure("workflow_failure", "unexpected fetch document")
    problems = doc.get("problems", [])
    for item in problems:
        if item.get("failure"):
            failure = item["failure"]
            raise SmokeFailure(classify(failure), f"fetch failure: {failure.get('class')}")
    if completed.returncode or doc.get("cancelled"):
        raise SmokeFailure("workflow_failure", "cpf failed without a site classification")
    network = doc.get("network", {})
    if network.get("wire_requests") != wire_count or wire_count < 1 or network.get("offline") is not False:
        raise SmokeFailure("workflow_failure", "live wire count disagrees with fetch JSON")
    selection = doc.get("selection", {})
    if (selection.get("kind"), selection.get("identity"), selection.get("members")) != (
        "problem", problem.identity, 1
    ) or len(problems) != 1:
        raise SmokeFailure("unrecognized_page", "fetch selected a different problem")
    item = problems[0]
    provenance = item.get("provenance") or {}
    if (item.get("identity") != problem.identity or item.get("outcome") != "committed"
            or provenance.get("status") != problem.success_status or provenance.get("from_cache") is not False
            or provenance.get("url") != problem.metadata_url):
        raise SmokeFailure("unrecognized_page", "no recognized, freshly fetched problem")
    answer_only = problem.identity.startswith("projecteuler:")
    optional_samples = problem.adapter == "ojuz"
    if not (answer_only or optional_samples) and any(note.get("kind") in {"no_samples", "zero_samples"} for note in item.get("warnings", [])):
        raise SmokeFailure("parser_failure", "recognized page has no samples")
    # A committed fetch implies adapter recognition. Inspect the published pairs
    # as well, since the fetch JSON does not contain a sample count.
    directory = workspace / "problems" / problem.identity.replace(":", "-")
    try:
        with (directory / "tests.toml").open("rb") as catalog_file:
            catalog = tomllib.load(catalog_file)
        samples = [entry for entry in catalog.get("test", []) if entry.get("origin") == "sample"]
        assert catalog["schema"] == 1
        if answer_only:
            with (directory / "problem.toml").open("rb") as problem_file:
                metadata = tomllib.load(problem_file)["problem"]
            assert metadata["kind"] == "output_only"
            assert not samples and not catalog.get("test", [])
            assert any(note.get("kind") == "no_samples" for note in item.get("warnings", []))
        elif optional_samples:
            with (directory / "problem.toml").open("rb") as problem_file:
                metadata = tomllib.load(problem_file)
            assert metadata["problem"]["kind"] in ("batch", "output_only")
            assert metadata["problem"].get("title")
            assert "check" not in metadata
            if not samples:
                assert any(note.get("kind") == "no_samples" for note in item.get("warnings", []))
            if item.get("attachment"):
                assert item["attachment"] == "attachments.zip"
                asset = directory / "attachments.zip"
                assert asset.is_file() and asset.stat().st_size <= 8 * 1024 * 1024
        else:
            assert samples
        assert catalog["fetch"]["upstream_samples"] == len(samples)
        assert catalog["fetch"]["txn"] == item["txn"]
        paths = set()
        for sample in samples:
            assert sample.get("enabled") is True
            for side in ("input", "answer"):
                relative = Path(sample[side])
                assert not relative.is_absolute() and ".." not in relative.parts
                path = directory.joinpath(*relative.parts)
                assert path not in paths and path.is_file()
                paths.add(path)
                # Empty sample sides are legal; their download hash must match.
                assert hashlib.sha256(path.read_bytes()).hexdigest() == sample["download"][f"{side}_sha256"]
    except (OSError, ValueError, KeyError, TypeError, AssertionError) as error:
        raise SmokeFailure("parser_failure", "parsed sample pairs are missing or invalid") from error
    return len(samples)


def select_problems(adapters=None, week=None):
    if adapters is not None:
        names = adapters.split(",")
        available = {problem.adapter: problem for problem in PROBLEMS}
        if not names or len(names) != len(set(names)) or any(name not in available for name in names):
            raise ValueError("--adapters must be distinct known adapter tokens separated by commas")
        selected = tuple(available[name] for name in names)
    else:
        if week is None:
            week = datetime.now(timezone.utc).isocalendar().week
        if type(week) is not int or not 1 <= week <= 53:
            raise ValueError("invalid ISO week")
        selected = tuple(problem for index, problem in enumerate(PROBLEMS) if index % 3 == week % 3)
    if sum(problem.max_requests for problem in selected) > REQUEST_BUDGET:
        raise ValueError("selected adapters exceed the 24-request reservation")
    return selected


def run_smoke(binary, runner=subprocess.run, *, adapters=None, week=None):
    selected = select_problems(adapters, week)
    failures = {}
    results = []
    wire_requests = 0
    with tempfile.TemporaryDirectory(prefix="cpf-live-smoke-") as temporary:
        root = Path(temporary)
        workspace = root / "workspace"
        workspace.mkdir()
        user_config = root / "user.toml"
        user_config.write_text("schema=1\n", encoding="utf-8")
        # A minimal workspace and explicit user config avoid templates, hooks,
        # offline configuration and caches inherited from the runner account.
        (workspace / "cpforge.toml").write_text("schema=1\n", encoding="utf-8")
        log = root / "transport.jsonl"
        log.touch()
        env = {key: value for key, value in os.environ.items()
               if not key.startswith(("CPF_HTTP_", "CPF_STORAGE_"))}
        env.update(CPF_CACHE_DIR=str(root / "permits"), CPF_HTTP_LOG=str(log))
        for problem in selected:
            try:
                before = read_log(log)
                check_budget(before)
                remaining = REQUEST_BUDGET - before.total()
                if remaining < problem.max_requests:
                    raise SmokeFailure("request_budget", "not enough requests remain for the next adapter")
                env["CPF_HTTP_SMOKE_BUDGET"] = str(remaining)
                completed = runner(
                    [str(binary), "--config", str(user_config), "fetch", problem.url, "--json"],
                    cwd=workspace, env=env, capture_output=True, text=True, timeout=920,
                )
                after = read_log(log)
                wire_requests = after.total()
                check_budget(after)
                count = sum(after[host] - before[host] for host in problem.wire_hosts)
                samples = verify_fetch(problem, completed, workspace, count)
                results.append({"identity": problem.identity, "wire_requests": count, "samples": samples})
            except SmokeFailure as error:
                failures.setdefault(error.classification, []).append(f"{problem.identity}: {error}")
                if error.classification in {"request_budget", "workflow_failure"}:
                    break
            except (OSError, ValueError, TypeError, AttributeError, subprocess.SubprocessError):
                failures.setdefault("workflow_failure", []).append(f"{problem.identity}: smoke invocation failed")
                break
        # Always account for the log, including on a failed invocation or timeout.
        try:
            counts = read_log(log)
            wire_requests = counts.total()
            check_budget(counts)
        except SmokeFailure as error:
            failures.setdefault(error.classification, []).append(str(error))
    return {"classes": sorted(failures), "failures": failures,
            "problems": results, "wire_requests": wire_requests}


def report_issues(classes, run_url, runner=subprocess.run):
    """Run only in the separate issues:write job; bodies never include site text."""
    if not classes or any(classification not in CLASSES for classification in classes):
        raise ValueError("invalid failure classes")

    def gh(*args, body=None):
        return runner(["gh", *args], input=body, text=True, capture_output=True, check=True).stdout

    def gh_list(*args):
        # Some gh releases print nothing instead of [] for an empty JSON list.
        return json.loads(gh(*args).strip() or "[]")

    labels = gh_list("label", "list", "--search", "live-smoke", "--json", "name", "--limit", "100")
    if not any(label["name"] == "live-smoke" for label in labels):
        gh("label", "create", "live-smoke", "--color", "D93F0B", "--description", "Advisory live-site smoke failures")
    for classification in sorted(set(classes)):
        prefix = f"[live-smoke] {classification}:"
        title = f"{prefix} {CLASSES[classification]}"
        body = (f"Advisory live smoke failed: {CLASSES[classification]}.\n\n"
                f"Run and diagnostics: {run_url}\n\n"
                "This workflow is advisory and must never be a required check.\n")
        issues = gh_list("issue", "list", "--state", "open", "--search",
                         f'"{prefix}" in:title', "--json", "number,title", "--limit", "100")
        matches = [issue["number"] for issue in issues if issue["title"].startswith(prefix)]
        if matches:
            number = str(min(matches))
            gh("issue", "edit", number, "--add-label", "live-smoke")
            gh("issue", "comment", number, "--body-file", "-", body=body)
        else:
            gh("issue", "create", "--title", title, "--label", "live-smoke", "--body-file", "-", body=body)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    run = commands.add_parser("run")
    run.add_argument("--cpf", type=Path, required=True)
    run.add_argument("--adapters", help="comma-separated adapter tokens; default rotates by UTC ISO week")
    report = commands.add_parser("report")
    report.add_argument("--classes", required=True, help="JSON array of failure classes")
    report.add_argument("--run-url", required=True)
    args = parser.parse_args()
    if args.command == "report":
        report_issues(json.loads(args.classes), args.run_url)
        return 0
    try:
        result = run_smoke(args.cpf.resolve(), adapters=args.adapters)
    except ValueError as error:
        parser.error(str(error))
    print(json.dumps(result, indent=2))
    if "GITHUB_OUTPUT" in os.environ:
        with Path(os.environ["GITHUB_OUTPUT"]).open("a", encoding="utf-8") as output:
            output.write(f"classes={json.dumps(result['classes'])}\n")
    return int(bool(result["classes"]))


if __name__ == "__main__":
    raise SystemExit(main())
