"""Offline EOJ fixture reproducibility, independent sample bytes and registration."""
from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import tomllib
import unittest
import ecnu_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.stack = []
        self.sides = []
        self.current = None
        self.first = False

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        classes = attrs.get('class', '').split()
        if tag == 'br':
            if self.current is not None:
                self.sides[self.current] += '\n'
                self.first = False
            return
        if tag in ('meta',):
            return
        self.stack.append((tag, classes))
        if tag == 'pre' and 'sample-content' in classes and any('problem-body' in c for _, c in self.stack):
            self.current = len(self.sides)
            self.sides.append('')
            self.first = True

    def handle_data(self, data):
        if self.current is not None:
            if self.first:
                data = data.removeprefix('\n')
                self.first = False
            self.sides[self.current] += data

    def handle_endtag(self, tag):
        if tag == 'pre':
            self.current = None
        if self.stack and self.stack[-1][0] == tag:
            self.stack.pop()

    def samples(self):
        sides = [s.replace('\r\n', '\n').replace('\r', '\n').replace('\u00a0', ' ') for s in self.sides]
        sides = [s + '\n' if s and not s.endswith('\n') else s for s in sides]
        return list(zip(sides[::2], sides[1::2]))


class EcnuFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8')) for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.ecnu-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_samples_and_request_counts(self):
        records = self.records()
        self.assertTrue({'ordinary', 'two-samples', 'description-only', 'statement-limits-ignored',
                         'title-number-mismatch', 'missing-header', 'bad-time', 'bad-memory',
                         'interactive-link', 'other-tags', 'entities', 'leading-newline',
                         'http-404', 'login-redirect', 'other-problem-redirect', 'input-no-slash',
                         'list', 'slug', 'contest', 'samples-64', 'samples-65'} <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'ecnu')
                expected = record['expect']
                exchanges = record.get('exchange', [])
                if 'failure' in expected:
                    refused = expected['failure'] == 'unsupported'
                    self.assertEqual(len(exchanges), 0 if refused else 1)
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                number = expected['identity'].split(':')[1]
                self.assertRegex(number, r'^[1-9][0-9]{0,5}$')
                self.assertEqual(expected['url'], f'https://acm.ecnu.edu.cn/problem/{number}/')
                self.assertEqual(len(exchanges), 2 if name == 'same-problem-redirect' else 1)
                self.assertEqual(exchanges[0]['url'], expected['url'])
                if expected['kind'] == 'interactive':
                    self.assertEqual(pairs, [])
                    self.assertEqual(expected['warnings'], ['interactive_samples_skipped'])
                    continue
                parser = Samples()
                raw = (fixtures.ROOT / name / exchanges[-1]['body']).read_text(encoding='utf-8')
                parser.feed(raw)
                self.assertEqual(parser.samples(), pairs)
        self.assertEqual(records['statement-limits-ignored']['expect']['limits'], {'time_ms': 2000, 'memory_bytes': 268435456})

    def test_private_builder_and_registries(self):
        with TemporaryDirectory(prefix='.ecnu-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'ecnu/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                "source_url='https://acm.ecnu.edu.cn/problem/1/'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n", encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            self.assertIn('ecnu/ordinary/body-0.html', site_fixtures.validate(archive, lock))
        for path in ['src/names.rs', 'src/sites/fixtures.rs', 'src/sites/tests.rs', 'src/cli.rs',
                     'src/ui/format.rs', 'src/http/test_hooks.rs', 'tests/http_tls_fixtures.py',
                     'scripts/live_smoke.py', 'tests/cli_fetch/from_html.rs', 'docs/contracts/storage.md']:
            self.assertIn('ecnu', (REPO / path).read_text(encoding='utf-8'), path)


if __name__ == '__main__':
    unittest.main()
