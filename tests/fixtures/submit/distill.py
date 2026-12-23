"""Small deterministic distill stand-in; it reads only the supplied captures."""
import os
from pathlib import Path
import sys
import time


def source(path):
    text = path.read_text()
    if os.environ.get("CPF_DISTILL_MODE") == "leaky":
        return text
    lines = []
    for line in text.splitlines(keepends=True):
        name = line.strip()
        if name.startswith('#include "') and name.endswith('"'):
            include = Path(name[10:-1])
            # Absolute includes deliberately exercise the documented limit.
            lines.append(line if include.is_absolute() else source(path.parent / include))
        elif name == "import helper":
            lines.append(source(path.parent / "helper.py"))
        else:
            lines.append(line.replace("helper.answer", "answer"))
    return "".join(lines)


def main():
    if sys.argv[1:] == ["--version"]:
        mode = os.environ.get("CPF_DISTILL_PROBE")
        if mode == "exit":
            return 1
        sys.stdout.buffer.write({"empty": b"", "long": b"x" * 300,
                                 "invalid": b"\xff\n"}.get(mode, b"distill 1.4.2\n"))
        return 0
    output = Path(sys.argv[2])
    inputs = list(map(Path, sys.argv[3:]))
    mode = os.environ.get("CPF_DISTILL_MODE")
    if mode in ("exit", "sleep"):
        output.with_name("sentinel").write_bytes(b"retained submit output\n")
    if mode == "exit":
        return 2
    if mode == "empty":
        return 0
    if mode == "link":
        output.symlink_to(inputs[0])
        return 0
    if mode == "badname":
        output.with_name("a\x01").write_text("x")
        return 0
    if mode == "many":
        for index in range(257):
            output.with_name(f"f{index:03}").write_text("x")
        return 0
    if mode == "copy-tree":
        first = inputs[0]
        index = first.parts.index("inputs") + 1
        root = Path(*first.parts[:index + 1])
        for path in sorted(root.rglob("*")):
            if not path.is_file():
                continue
            destination = output / path.relative_to(root)
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(path.read_bytes())
        return 0
    if mode == "sleep":
        ready = os.environ.get("CPF_DISTILL_READY")
        if ready:
            Path(ready).write_text("ready")
        time.sleep(30)
    if mode == "renamed":
        output = output.with_name("sol.cpp")
    inline = "".join(map(source, inputs))
    output.write_text(inline)
    if mode == "second":
        output.with_name("full.cpp").write_text(
            inline + "\n#error The secondary output must stay untested\n")
    if mode == "extras":
        for index in reversed(range(20)):
            destination = output.parent / "extra" / f"f{index:02}.cpp"
            destination.parent.mkdir(exist_ok=True)
            destination.write_text(inline)
    if mode == "collision":
        output.with_name("grader.cpp").write_text("foreign\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
