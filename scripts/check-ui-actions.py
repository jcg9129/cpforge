#!/usr/bin/env python3
"""Check or regenerate the UI reference from the Rust action catalogue (no build)."""
import argparse
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parents[1]
START = "<!-- ui-actions:start -->\n"
END = "<!-- ui-actions:end -->"


def action_text(variant, fields, names):
    name = names[variant]
    if not fields:
        return f'"{name}"'
    parameter, value = fields.strip().rstrip(",").split(":", 1)
    value = value.strip()
    if value.startswith("Playback::"):
        value = f'"{value.split("::")[1].lower()}"'
    return f'{{ action = "{name}", {parameter.strip()} = {value} }}'


def norm(fields):
    return " ".join((fields or "").strip().rstrip(",").split())


def describe(descriptions, variant, fields):
    """A description arm may name parameter values (`{ failed: true }`)."""
    key = (variant, norm(fields))
    if key in descriptions:
        return descriptions[key]
    return descriptions[(variant, "..")] if (variant, "..") in descriptions else descriptions[(variant, "")]


def table():
    vocabulary = (ROOT / "src/config/key_action.rs").read_text()
    names_part, descriptions_part = vocabulary.split("pub const fn description", 1)
    pattern = r'Self::(\w+)(?:\s*\{[^}]*\})?\s*=>\s*"([^"]*)"'
    names = dict(re.findall(pattern, names_part))
    descriptions = {
        (variant, norm(fields)): text
        for variant, fields, text in re.findall(
            r'Self::(\w+)(?:\s*\{([^}]*)\})?\s*=>\s*"([^"]*)"', descriptions_part
        )
    }
    source = (ROOT / "src/config/key_actions.rs").read_text()
    catalogue, aliases_part = source.split("pub const ALIASES", 1)
    rows = ["| Action | Parameters | String shorthand | Description |", "|---|---|---|---|"]
    specs = re.findall(r'Spec\s*\{\s*action:\s*Action::(\w+)(?:\s*\{([^}]*)\})?,\s*parameter:\s*(None|Some\(\("[^"]*",\s*"[^"]*"\)\)),?\s*\}', catalogue)
    assert len(specs) == len(names) == 76
    for variant, fields, parameter in specs:
        params = re.findall(r'"([^"]*)"', parameter)
        params = ": ".join(params).replace(" | ", " \\| ") if params else "—"
        rows.append(f'| `{names[variant]}` | {params} | `{action_text(variant, fields, names)}` | {describe(descriptions, variant, fields)} |')
    aliases_part = aliases_part.split("/// Errors", 1)[0]
    aliases = re.findall(r'\(\s*"([^"]+)",\s*Action::(\w+)(?:\s*\{([^}]*)\})?,?\s*\)', aliases_part)
    assert len(aliases) == 17
    for name, variant, fields in aliases:
        rows.append(f'| `{name}` | — (alias) | `{action_text(variant, fields, names)}` | {describe(descriptions, variant, fields)} |')
    return "\n".join(rows) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--write", action="store_true", help="update the marked action table")
    args = parser.parse_args()
    path = ROOT / "docs/commands.md"
    text = path.read_text()
    before, remainder = text.split(START, 1)
    actual, after = remainder.split(END, 1)
    expected = table()
    if args.write:
        path.write_text(before + START + expected + END + after)
    else:
        assert actual == expected, "UI action reference drifted; run scripts/check-ui-actions.py --write"
        print("UI action reference matches all 76 actions and 17 aliases")


if __name__ == "__main__":
    main()
