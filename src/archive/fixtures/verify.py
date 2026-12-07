"""Independent archive manifest bounds and canonical JSON vectors; no Rust build.
Run: python3 -B src/archive/fixtures/verify.py
"""
import copy
import hashlib
import json
import re
from pathlib import Path

ROOT = Path(__file__).parent
CAP = 16_408_576
HEX = "a" * 64


def encode(value):
    return json.dumps(value, ensure_ascii=False, separators=(",", ":")).encode()


def unique(pairs):
    result = {}
    for key, value in pairs:
        assert key not in result
        result[key] = value
    return result


def worst(base):
    value = copy.deepcopy(base)
    value["cpf_version"] = "v" * 32
    value["profile"] = "p" * 64
    value["source_object"] = "unix:18446744073709551615:18446744073709551615"
    value["contests"] = [dict(dir=f"c{i:02}" + "x" * 61, identity="i" * 256, label="L" * 16) for i in range(64)]
    value["contests_dropped"] = 2**32 - 1
    value["externals"] = [dict(kind="template", value=dict(head=dict(utf8='"' * 512), len=str(2**64-1), truncated=True, sha256=HEX), key='"' * 256) for _ in range(256)]
    value["externals_dropped"] = 2**32 - 1
    value["omissions"] = [dict(what="config_too_large", count=2**32-1, bytes=str(2**64-1)) for _ in range(16)]
    value["config_sha256"] = HEX
    entries = [copy.deepcopy(value["entries"][0])]
    prefix = []
    for letter, length in [("x", 255), ("y", 255), ("z", 255), ("w", 245)]:
        prefix.append(letter * length)
        entries.append(dict(tree="problem", path="/".join(prefix), kind="dir", **{"class": None}, size="0", sha256=None, source_sha256=None, exec=False))
    for i in range(9995):
        entries.append(dict(tree="problem", path="/".join(prefix + [f"entry{i:05}"]), kind="file", **{"class": "tests:custom"}, size=str(268435456 if i < 4 else 0), sha256=HEX, source_sha256=None, exec=True))
    value["entries"] = entries
    return value


def summary(manifest):
    return dict(schema=1, document="archive_summary", platform="unix",
                snapshot=manifest["snapshot"], kind="problem", identity="local:" + "p"*64,
                dir="p"*64, title='"'*1024, url='"'*2048,
                tags=[f"tag{i:02}" + "x"*27 for i in range(64)], status="s"*32,
                created_at=manifest["created_at"], updated_at=manifest["created_at"],
                solved_at=manifest["created_at"], archived_at=manifest["created_at"],
                contests=manifest["contests"], layout_path="/".join(["a"*255, "b"*255, "c"*255, "d"*245, "e"*10]),
                title_truncated=True, url_truncated=True)


def verify_hostile(base, raw):
    """Check vector construction, including raw rejections lost by JSON decoding.

    Semantic refusal reasons are asserted by the Rust table-driven unit tests.
    """
    vectors = json.loads((ROOT / "restore_hostile.json").read_bytes(), object_pairs_hook=unique)
    assert vectors["base"] == "manifest.json"
    names = set()

    def no_float(_):
        raise ValueError("non-integer number")

    def integer(text):
        number = int(text)
        if not -(2**63) <= number <= 2**64 - 1:
            raise ValueError("integer overflow")
        return number

    for vector in vectors["vectors"]:
        assert vector["name"] not in names
        names.add(vector["name"])
        assert re.fullmatch(r"[a-z][a-z0-9_]*", vector["reason"])
        assert isinstance(vector["entry"], str) and vector["entry"]
        if "replace" in vector:
            needle, replacement = vector["replace"]
            assert raw.count(needle) == 1
            try:
                json.loads(raw.replace(needle, replacement, 1), object_pairs_hook=unique,
                           parse_float=no_float, parse_int=integer)
            except (AssertionError, ValueError):
                pass
            else:
                raise AssertionError(vector["name"])
        else:
            value = copy.deepcopy(base)
            for pointer, replacement in vector["set"].items():
                parts = pointer.split("/")[1:]
                parent = value
                for part in parts[:-1]:
                    parent = parent[int(part)] if isinstance(parent, list) else parent[part]
                member = int(parts[-1]) if isinstance(parent, list) else parts[-1]
                parent[member] = replacement
            if "remove" in vector:
                parts = vector["remove"].split("/")[1:]
                parent = value
                for part in parts[:-1]:
                    parent = parent[int(part)] if isinstance(parent, list) else parent[part]
                del parent[parts[-1]]
            assert value != base, vector["name"]
            assert json.loads(encode(value), object_pairs_hook=unique) == value
    print(f"archive hostile manifests: {len(names)} vectors checked")


def verify():
    data = (ROOT / "manifest.json").read_bytes().rstrip(b"\n")
    base = json.loads(data, object_pairs_hook=unique)
    assert encode(base) == data
    value = worst(base)
    encoded = encode(value)
    assert len(value["entries"]) == 10000
    assert max(len(e["path"].encode()) for e in value["entries"]) == 1024
    assert sum(int(e["size"]) for e in value["entries"]) == 1073741824
    entry_length = max(len(encode(e)) for e in value["entries"])
    assert entry_length <= 1293
    assert len(encoded) <= CAP
    assert len(encode(summary(value))) <= 65536
    vectors = json.loads((ROOT / "bounds.json").read_bytes())
    assert vectors == dict(manifest_bytes=len(encoded), entry_bytes=entry_length, sha256=hashlib.sha256(encoded).hexdigest(), summary_bytes=len(encode(summary(value))))
    padded = data[:-1] + b',"extension":"' + b'x' * (CAP - len(data) - 15) + b'"}'
    assert len(padded) == CAP
    assert json.loads(padded, object_pairs_hook=unique)["snapshot"] == base["snapshot"]
    verify_hostile(base, data.decode())
    print(f"archive manifest: {len(encoded)} bytes; largest entry {entry_length}; C and C+1 vectors")


if __name__ == "__main__":
    verify()
