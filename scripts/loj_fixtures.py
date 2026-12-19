"""Rebuild the synthetic LibreOJ public API fixtures; standard library only."""
import copy
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent / "tests" / "fixtures" / "sites" / "loj"
URL = "https://loj.ac/p/1"
API = "https://api.loj.ac/api/problem/getProblem"
REQUEST = ('{"displayId":1,"localizedContentsOfLocale":"en_US","tagsOfLocale":"en_US",'
           '"samples":true,"judgeInfo":true,"judgeInfoToBePreprocessed":true,'
           '"statistics":false,"discussionCount":false,"permissionOfCurrentUser":false,'
           '"lastSubmissionAndLastAcceptedSubmission":false}')
BASE = {
    "meta": {"displayId": 1, "type": "Traditional"},
    "localizedContentsOfLocale": {"title": " Synthetic   Sum ", "contentSections": []},
    "judgeInfo": {"timeLimit": 2000, "memoryLimit": 512, "checker": {"type": "lines"}},
    "samples": [{"inputData": "1 2", "outputData": "3"}],
}


def toml(value):
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, bool):
        return str(value).lower()
    if isinstance(value, int):
        return str(value)
    if isinstance(value, list):
        return "[" + ", ".join(map(toml, value)) + "]"
    return "{" + ", ".join(f"{key} = {toml(item)}" for key, item in value.items()) + "}"


def case(name, data=None, *, failure=None, reason=None, warnings=None, title="Synthetic Sum",
         time_ms=2000, memory_bytes=512 << 20, kind="batch", pairs=None,
         status=201, headers=None, raw=None, url=URL, wire=True, crlf=False, encoding="identity"):
    directory = ROOT / name
    directory.mkdir(parents=True, exist_ok=True)
    if failure:
        expect = {"failure": failure}
        if reason is not None:
            expect["reason"] = reason
    else:
        limits = {}
        if time_ms is not None:
            limits["time_ms"] = time_ms
        if memory_bytes is not None:
            limits["memory_bytes"] = memory_bytes
        if pairs is None:
            pairs = [("1 2\n", "3\n")]
        assert len(pairs) == len(set(pairs)), "sample pairs must be distinct"
        expect = {"identity": "loj:1", "url": URL, "kind": kind, "limits": limits,
                  "availability": {"title": title is not None, "kind": True,
                                   "time_ms": time_ms is not None, "memory_bytes": memory_bytes is not None},
                  "warnings": warnings or [],
                  "samples": [{"input": a, "answer": b} for a, b in pairs]}
        if title is not None:
            expect["title"] = title
    text = f'adapter = "loj"\ninput = {toml(url)}\nselection = "problem"\nexpect = {toml(expect)}\n'
    if wire:
        body = raw if raw is not None else json.dumps(data if data is not None else BASE, ensure_ascii=False, indent=2)
        body = body.encode()
        if crlf:
            body = body.replace(b"\n", b"\r\n")
        (directory / "body-0.json").write_bytes(body)
        exchange = {"method": "POST", "request_body": REQUEST, "url": API, "conditional": False,
                    "status": status, "headers": headers or [["Content-Type", "application/json"]],
                    "body": "body-0.json", "body_encoding": encoding}
        text += "\n[[exchange]]\n" + "".join(f"{k} = {toml(v)}\n" for k, v in exchange.items())
    (directory / "case.toml").write_text(text, encoding="utf-8", newline="\n")


def changed(*path, value):
    data = copy.deepcopy(BASE)
    target = data
    for key in path[:-1]:
        target = target[key]
    target[path[-1]] = value
    return data


def main():
    case("ordinary")
    large = changed("localizedContentsOfLocale", "contentSections", value=["x" * 70000])
    case("large-201", large)
    case("vary-post-headers", headers=[["Content-Type", "application/json"], ["Vary", "Content-Type, Content-Length"]])
    boundaries = changed("judgeInfo", "timeLimit", value=2**53)
    boundaries["judgeInfo"]["memoryLimit"] = 2**33
    case("limits-boundaries", boundaries, time_ms=2**53, memory_bytes=2**53)
    case("gzip-201", large, encoding="gzip", headers=[["Content-Type", "application/json"], ["Content-Encoding", "gzip"]])
    data = changed("judgeInfo", "checker", "type", value="custom")
    data["samples"].append({"inputData": "4 5\n", "outputData": "9\n"})
    case("custom-two-samples", data, warnings=["multiple_answers_hint"], pairs=[("1 2\n", "3\n"), ("4 5\n", "9\n")])
    case("floats", changed("judgeInfo", "checker", "type", value="floats"), warnings=["tolerance_hint"])
    case("interaction", changed("meta", "type", value="Interaction"), kind="interactive", pairs=[], warnings=["interactive_samples_skipped"])
    case("interaction-missing-samples", {k: v for k, v in changed("meta", "type", value="Interaction").items() if k != "samples"},
         kind="interactive", pairs=[], warnings=["interactive_samples_skipped"])
    for value in ["SubmitAnswer", "Other", None]:
        case("kind-" + str(value).lower(), changed("meta", "type", value=value), failure="unsupported", reason="kind")
    case("unknown", {"error": "NO_SUCH_PROBLEM"}, failure="not_found", reason="")
    for value in ["OTHER_ERROR", None, 1, {}]:
        case("error-" + str(type(value).__name__), {"error": value}, failure="parser_failure", reason="metadata")
    for name, raw in [("malformed", "{"), ("json-array", "[]"), ("json-null", "null")]:
        case(name, raw=raw, failure="parser_failure", reason="metadata")
    case("missing-members", {"meta": BASE["meta"], "samples": BASE["samples"]}, title=None, time_ms=None, memory_bytes=None,
         warnings=["title_unparsed", "limits_unparsed{time_ms}", "limits_unparsed{memory_bytes}"])
    case("long-title", changed("localizedContentsOfLocale", "title", value="x" * 1025), title=None, warnings=["title_unparsed"])
    case("empty-title", changed("localizedContentsOfLocale", "title", value=" \t "), title=None, warnings=["title_unparsed"])
    case("fallback-locale", changed("localizedContentsOfLocale", "title", value=" 合成  求和 "), title="合成 求和")
    for field, expected_field in [("timeLimit", "time_ms"), ("memoryLimit", "memory_bytes")]:
        for label, value in [("missing", None), ("string", "2000"), ("fraction", 0.5), ("zero", 0), ("negative", -1), ("overflow", 2**63 - 1)]:
            data = changed("judgeInfo", field, value=value)
            if label == "missing":
                del data["judgeInfo"][field]
            case(f"{field}-{label}", data, **{expected_field: None}, warnings=["limits_unparsed{" + expected_field + "}"])
    for name, value in [("mismatch", 2), ("string", "1"), ("missing", None)]:
        case("displayId-" + name, changed("meta", "displayId", value=value), failure="unrecognized", reason="redirect")
    for name, value in [("null", None), ("object", {}), ("string", "")]:
        case("samples-" + name, changed("samples", value=value), failure="parser_failure", reason="pairing")
    data = copy.deepcopy(BASE)
    del data["samples"]
    case("samples-missing", data, failure="parser_failure", reason="pairing")
    for count in [0, 64, 65]:
        data = changed("samples", value=[{"inputData": str(i), "outputData": str(i + 10)} for i in range(count)])
        if count == 65:
            case("65-samples", data, failure="parser_failure", reason="pairing")
        else:
            case(f"{count}-samples", data, pairs=[(f"{i}\n", f"{i + 10}\n") for i in range(count)], warnings=["no_samples"] if count == 0 else [])
    for field in ["inputData", "outputData"]:
        for name, value in [("missing", None), ("number", 7)]:
            data = copy.deepcopy(BASE)
            if name == "missing":
                del data["samples"][0][field]
            else:
                data["samples"][0][field] = value
            case(f"{field}-{name}", data, failure="parser_failure", reason="pairing")
    pairs = [("", ""), ("\r\n4\r5\r", "x\n\n"), (" é\u00a0<&>\n", "\t9 "), ("10\n", "11\n")]
    data = changed("samples", value=[{"inputData": a, "outputData": b} for a, b in pairs])
    case("final-lf", data, pairs=[("", ""), ("\r\n4\r5\r\n", "x\n\n"), (" é\u00a0<&>\n", "\t9 \n"), ("10\n", "11\n")], crlf=True)
    case("403", status=403, raw="blocked", failure="challenge", reason="")
    case("429", status=429, failure="rate_limited", reason="")
    case("challenge-header", headers=[["cf-mitigated", "challenge"]], failure="challenge", reason="")
    case("challenge-body", raw="<html><head><title>Just a moment...</title></head></html>", failure="challenge", reason="")
    case("redirect", status=302, headers=[["Location", URL]], failure="network", reason="redirect")
    for name, url in [("home", "https://loj.ac/"), ("zero", "https://loj.ac/p/0"), ("leading-zero", "https://loj.ac/p/01"),
                      ("eight-digits", "https://loj.ac/p/12345678"), ("alpha", "https://loj.ac/p/a"),
                      ("plus", "https://loj.ac/p/+1"), ("submit", URL + "/submit"), ("contest", "https://loj.ac/contest/1"),
                      ("bulk", "https://loj.ac/problems"), ("api-host", API), ("www", "https://www.loj.ac/p/1"),
                      ("userinfo", "https://u@loj.ac/p/1"), ("port", "https://loj.ac:8443/p/1"),
                      ("encoded", "https://loj.ac/p/%31")]:
        case("unsupported-" + name, url=url, failure="unsupported", wire=False)
    case("problem-alias", url="http://loj.ac/problem/1/?locale=zh_CN#samples")


if __name__ == "__main__":
    main()
