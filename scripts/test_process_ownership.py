"""Keep production child creation inside authorised boundaries (E §3.1)."""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parents[1]
RAW = re.compile(r'(?:br|cr|r)(#*)"')
CHAR = re.compile(r"(?:b)?'(?:\\u\{[0-9a-fA-F_]+\}|\\x[0-9a-fA-F]{2}|\\.|[^'\\\n])'")
STRING = re.compile(r'(?:b|c)?"')


def code_only(source):
    """Mask Rust comments and literals, preserving offsets and line numbers."""
    result = list(source)
    i = 0
    while i < len(source):
        start = i
        if source.startswith('//', i):
            end = source.find('\n', i)
            i = len(source) if end < 0 else end
        elif source.startswith('/*', i):
            depth = 1
            i += 2
            while depth:
                if i == len(source):
                    raise AssertionError('unterminated Rust comment')
                if source.startswith('/*', i):
                    depth += 1
                    i += 2
                elif source.startswith('*/', i):
                    depth -= 1
                    i += 2
                else:
                    i += 1
        else:
            raw = RAW.match(source, i)
            char = CHAR.match(source, i)
            string = STRING.match(source, i)
            if raw:
                closing = '"' + raw[1]
                end = source.find(closing, i + len(raw[0]))
                if end < 0:
                    raise AssertionError('unterminated Rust raw string')
                i = end + len(closing)
            elif char:
                i += len(char[0])
            elif string:
                i += len(string[0])
                while i < len(source):
                    if source[i] == '\\':
                        i += 2
                    elif source[i] == '"':
                        i += 1
                        break
                    else:
                        i += 1
            else:
                i += 1
                continue
        for k in range(start, i):
            if result[k] != '\n':
                result[k] = ' '
    return ''.join(result)


def closing(code, start):
    left = code[start]
    right = {'[': ']', '{': '}', '(': ')'}[left]
    depth = 1
    for i in range(start + 1, len(code)):
        if code[i] == left:
            depth += 1
        elif code[i] == right:
            depth -= 1
            if depth == 0:
                return i
    raise AssertionError(f'unbalanced Rust delimiter at {start}')


def cfg_possible(expression):
    """Can this cfg hold with test=false? Other predicates remain unknown."""
    expression = expression.strip()
    if expression == 'test':
        return False, False
    match = re.fullmatch(r'(all|any|not)\s*\((.*)\)', expression, re.S)
    if not match:
        return False, True
    parts = []
    depth = 0
    start = 0
    for i, character in enumerate(match[2]):
        if character == '(':
            depth += 1
        elif character == ')':
            depth -= 1
        elif character == ',' and depth == 0:
            parts.append(match[2][start:i])
            start = i + 1
    parts.append(match[2][start:])
    values = [cfg_possible(part) for part in parts if part.strip()]
    if match[1] == 'not':
        if len(values) != 1:
            raise AssertionError('invalid not cfg')
        return not values[0][1], not values[0][0]
    combine = all if match[1] == 'all' else any
    return combine(v[0] for v in values), combine(v[1] for v in values)


def production(source):
    """Remove items gated on test, including their out-of-line mod declarations."""
    code = code_only(source)
    result = list(code)
    pattern = r'#\s*\[\s*cfg\s*\('
    for match in re.finditer(pattern, code):
        if result[match.start()] == ' ':
            continue
        opening = match.end() - 1
        if cfg_possible(code[opening + 1:closing(code, opening)])[1]:
            continue
        end_attr = closing(code, code.index('[', match.start())) + 1
        i = end_attr
        # Skip other attributes on the same item.
        while True:
            while i < len(code) and code[i].isspace():
                i += 1
            if code.startswith('#[', i):
                i = closing(code, i + 1) + 1
            else:
                break
        angle = 0
        while i < len(code):
            if code[i] in '[(':
                i = closing(code, i) + 1
                continue
            if code[i] in ';{}' or (code[i] == ',' and angle == 0):
                break
            if code[i] == '<':
                angle += 1
            elif code[i] == '>':
                angle = max(0, angle - 1)
            i += 1
        if i == len(code):
            raise AssertionError('test item has no terminator')
        end = closing(code, i) + 1 if code[i] == '{' else i + int(code[i] != '}')
        for k in range(match.start(), end):
            if result[k] != '\n':
                result[k] = ' '
    return ''.join(result)


# Command references are forbidden outside the boundary, including use aliases
# and Default construction. A borrowed type annotation does not create a child.
COMMAND = re.compile(r'\b(?:std\s*::\s*)?process\s*::\s*(?:\{[^;]*\bCommand\b|Command\b)|\bCommand\s*::\s*(?:new|default|spawn|output|status)\b', re.S)
NATIVE = re.compile(r'\b(?:fork|vfork|posix_spawnp?|exec[lv](?:e|p|pe)?|CreateProcess(?:AsUser|WithLogon|WithToken)?[AW]?)\b')


def violations(source):
    code = production(source)
    found = []
    for pattern in [COMMAND, NATIVE]:
        for match in pattern.finditer(code):
            # supervisor's fixture gate accepts a borrowed Command to install
            # pre_exec, but neither constructs nor launches it.
            if (pattern is COMMAND
                    and re.search(r'&\s*mut\s*$', code[:match.start()])
                    and not re.match(r'\s*::', code[match.end():])):
                continue
            found.append(source.count('\n', 0, match.start()) + 1)
    # Nested use trees: use std::{process::{Command as ChildCommand, ...}}.
    for match in re.finditer(r'\buse\b[^;]*;', code):
        if (re.search(r'\bstd\b', match[0])
                and re.search(r'\bprocess\b', match[0])
                and re.search(r'\bCommand\b|\bprocess\s+as\b', match[0])):
            found.append(source.count('\n', 0, match.start()) + 1)
    # The only method named spawn allowed here is a visibly constructed thread
    # Builder. This also catches launching a borrowed/aliased Command.
    thread_spawns = set()
    for match in re.finditer(r'\b(?:std\s*::\s*)?thread\s*::\s*Builder\s*::\s*new\s*\(', code):
        i = closing(code, match.end() - 1) + 1
        while method := re.match(r'\s*(\.)\s*(name|stack_size|spawn)\s*\(', code[i:]):
            dot = i + method.start(1)
            if method[2] == 'spawn':
                thread_spawns.add(dot)
                break
            i = closing(code, i + method.end() - 1) + 1
    for match in re.finditer(r'\.\s*spawn\s*\(', code):
        if match.start() not in thread_spawns:
            found.append(source.count('\n', 0, match.start()) + 1)
    return sorted(set(found))


def modules(source, module_dir, attribute_dir=None):
    """Follow production mod declarations on every platform and feature set."""
    code = production(source)
    if attribute_dir is None:
        attribute_dir = module_dir
    pattern = r'\bmod\s+([a-zA-Z_][a-zA-Z_0-9]*)\s*([;{])'
    end = 0
    for match in re.finditer(pattern, code):
        if match.start() < end:
            continue
        name, delimiter = match.groups()
        if delimiter == '{':
            end = closing(code, match.end() - 1)
            yield from modules(source[match.end():end], module_dir / name)
        else:
            # Attributes immediately preceding the declaration can override the
            # filename (platform backends use this Rust mechanism).
            prefix = source[:match.start()]
            attrs = re.search(r'((?:\s*#\[[^\]]*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?$', prefix)
            override = re.search(r'#\[path\s*=\s*"([^"]+)"\]', attrs[1]) if attrs else None
            candidates = [attribute_dir / override[1]] if override else [module_dir / f'{name}.rs', module_dir / name / 'mod.rs']
            existing = [p for p in candidates if p.is_file()]
            if len(existing) != 1:
                raise AssertionError(f'cannot resolve production module {module_dir}::{name}: {candidates}')
            yield existing[0]


class ProcessOwnership(unittest.TestCase):
    def test_handoff_helpers_spawn_only_through_supervisor_transaction(self):
        helper = production((ROOT / 'src' / 'supervisor' / 'helper.rs').read_text(encoding='utf-8'))
        declaration = re.search(r'\basync\s+fn\s+handoff_helper\s*\(', helper)
        self.assertIsNotNone(declaration)
        start = helper.index('{', declaration.end())
        body = helper[start + 1:closing(helper, start)]
        calls = [
            r'let\s+creator\s*=\s*Creator\s*::\s*start\s*\(\s*\)\s*\?',
            r'let\s+admission\s*=\s*admit\s*\(\s*\)\s*\?',
            r'create_root\s*\(\s*&creator\s*,\s*spec\s*,\s*admission\s*,',
            r'wait_root\s*\(\s*root\s*,',
        ]
        offsets = []
        for pattern in calls:
            matches = list(re.finditer(pattern, body))
            self.assertEqual(len(matches), 1, pattern)
            offsets.append(matches[0].start())
        self.assertEqual(offsets, sorted(offsets))
        clipboard = production((ROOT / 'src' / 'submit' / 'clipboard.rs').read_text(encoding='utf-8'))
        self.assertEqual(len(re.findall(r'\bsupervisor\s*::\s*handoff_helper\s*\(', clipboard)), 1)
        self.assertEqual(violations(clipboard), [])
        browser = production((ROOT / 'src' / 'ui' / 'browser.rs').read_text(encoding='utf-8'))
        self.assertEqual(len(re.findall(r'\bhandoff_helper\s*\(', browser)), 1)
        self.assertEqual(violations(browser), [])

    def test_production_process_creation_is_owned_by_supervisor_sys(self):
        pending = [ROOT / 'src' / 'lib.rs', ROOT / 'src' / 'main.rs']
        seen = set()
        failures = []
        while pending:
            path = pending.pop()
            if path in seen:
                continue
            seen.add(path)
            source = path.read_text(encoding='utf-8')
            relative = path.relative_to(ROOT)
            # E §3.1 rule 7 grants the UI runner its own cpf children and
            # src/editor.rs the shared UI / cpf edit foreground editor.
            if (relative.parts[:3] != ('src', 'supervisor', 'sys')
                    and relative.as_posix() not in ('src/ui/runner.rs', 'src/editor.rs')):
                failures.extend(f'{relative.as_posix()}:{line}' for line in violations(source))
            module_dir = path.parent if path.name in ('lib.rs', 'main.rs', 'mod.rs') else path.with_suffix('')
            pending.extend(modules(source, module_dir, path.parent))
        self.assertGreater(len(seen), 100, 'module walk must not be vacuous')
        self.assertIn(ROOT / 'src' / 'http' / 'client.rs', seen)
        self.assertIn(ROOT / 'src' / 'ui' / 'runner.rs', seen)
        self.assertIn(ROOT / 'src' / 'editor.rs', seen)
        self.assertIn(ROOT / 'src' / 'supervisor' / 'sys' / 'linux.rs', seen)
        self.assertIn(ROOT / 'src' / 'supervisor' / 'sys' / 'macos.rs', seen)
        self.assertIn(ROOT / 'src' / 'supervisor' / 'sys' / 'windows.rs', seen)
        self.assertEqual(failures, [])

    def test_audit_detects_creation_and_aliases_but_ignores_test_items_and_literals(self):
        for source in [
            'std::process::Command::new("python").status();',
            'use std::process::Command as Child; Child::new("python").spawn();',
            'use std::{process::{Command as Child, Stdio}};',
            'use std::{process as child};',
            'use libc::fork as make_child;',
            'fn bad(command: &mut std::process::Command) { command.spawn(); }',
            '&mut std::process::Command::new("python");',
            'unsafe { windows_sys::Win32::System::Threading::CreateProcessW() };',
        ]:
            with self.subTest(source=source):
                self.assertEqual(violations(source), [1])
        source = '''// std::process::Command::new("comment")
const TEXT: &str = r#"Command::new("literal"); { /* */ }"#;
/* outer /* libc::fork() */ std::process::Command */
#[cfg(test)] mod tests { fn child() { Command::new("test").spawn(); } }
#[cfg(all(test, feature = "hooks"))] fn test_child() { libc::fork(); }
#[cfg(all(feature = "hooks", test))] mod more_tests { Command::new("test"); }
'''
        self.assertEqual(violations(source), [])
        self.assertEqual(violations('std::thread::Builder::new().name("worker".into()).spawn(|| {});'), [])
        self.assertEqual(list(modules('#[cfg(test)] mod absent;', ROOT / 'src')), [])
        self.assertEqual(violations('#[cfg(not(test))] fn child() { libc::fork(); }'), [1])
        self.assertEqual(violations('#[cfg(any(test, feature="hooks"))] fn child() { libc::fork(); }'), [1])


if __name__ == '__main__':
    unittest.main()
