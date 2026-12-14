"""Independent cache maintenance document scalar and bound checks."""
import json
from pathlib import Path


def unique(pairs):
    result = {}
    for key, value in pairs:
        assert key not in result, key
        result[key] = value
    return result


def read(data):
    assert len(data) <= 256
    value = json.loads(data, object_pairs_hook=unique)
    assert type(value["schema"]) is int and value["schema"] == 1
    assert value["document"] == "cache_clear"
    assert value["platform"] in ("unix", "windows")
    for name in ("removed", "bytes", "busy", "errors"):
        number = value[name]
        assert isinstance(number, str) and number.isascii() and number.isdecimal()
        assert number == str(int(number)) and int(number) <= 2**64 - 1
    assert type(value["exit"]) is int and value["exit"] in (0, 6, 8)
    return value


def verify():
    fixture = Path(__file__).with_name("cache_clear.json").read_bytes().strip()
    value = read(fixture)
    assert value["removed"] == str(2**64 - 1)
    for platform in ("unix", "windows"):
        maximum = dict(schema=1, document="cache_clear", platform=platform,
                       removed=str(2**64 - 1), bytes=str(2**64 - 1),
                       busy=str(2**64 - 1), errors=str(2**64 - 1), exit=8)
        encoded = json.dumps(maximum, separators=(",", ":")).encode()
        assert read(encoded) == maximum
    for field, invalid in (("schema", True), ("removed", 1), ("bytes", "01"),
                           ("busy", "18446744073709551616"), ("errors", "-1"),
                           ("exit", 11), ("platform", "linux")):
        bad = dict(value)
        bad[field] = invalid
        try:
            read(json.dumps(bad, separators=(",", ":")).encode())
        except (AssertionError, ValueError):
            pass
        else:
            raise AssertionError((field, invalid))
    print("cache maintenance: scalar validation and 256-byte bound on both platforms")


if __name__ == "__main__":
    verify()
