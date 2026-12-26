"""Offline Dotcpp fixture bytes, independent sample extraction and registration."""
from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import re
import tomllib
import unittest
import dotcpp_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.stack = []
        self.sides = []
        self.active = False

    def handle_starttag(self, tag, attrs):
        classes = dict(attrs).get('class', '').split()
        if tag in ('main', 'div', 'aside', 'pre'):
            self.stack.append((tag, classes))
        if tag == 'pre' and 'sampledata' in classes and any('article-text' in c for _, c in self.stack):
            self.active = True
            self.sides.append('')
        elif tag == 'br' and self.active:
            self.sides[-1] += '\n'

    def handle_data(self, data):
        if self.active:
            self.sides[-1] += data

    def handle_endtag(self, tag):
        if tag == 'pre':
            self.active = False
        if tag in ('main', 'div', 'aside', 'pre'):
            self.stack.pop()

    def pairs(self):
        sides = []
        for text in self.sides:
            text = text.replace('\r\n', '\n').replace('\r', '\n').replace('\xa0', ' ')
            if text.startswith('\n'):
                text = text[1:]
            if text and not text.endswith('\n'):
                text += '\n'
            sides.append(text)
        return list(zip(sides[::2], sides[1::2]))


class DotcppFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8')) for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_byte_identical(self):
        with TemporaryDirectory(prefix='.dotcpp-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_samples_and_canonical_request_counts(self):
        records = self.records()
        self.assertTrue({'ordinary', 'two-pairs', 'placeholder', 'bracket-title', 'title-number-mismatch',
                         'malformed-limits', 'missing-time', 'unknown-id', 'other-notice', 'output-first',
                         'sidebar', 'apex-input', 'contest', 'oj-contest', 'status', 'login-redirect'} <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'dotcpp')
                expected = record['expect']
                exchanges = record.get('exchange', [])
                self.assertEqual(len(exchanges), 0 if expected.get('failure') == 'unsupported' else 1)
                for exchange in exchanges:
                    self.assertRegex(exchange['url'], r'^https://www\.dotcpp\.com/oj/problem[1-9][0-9]{3,5}\.html$')
                if 'failure' in expected:
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertEqual(expected['identity'], 'dotcpp:' + re.search(r'problem(\d+)\.html$', expected['url'])[1])
                self.assertEqual(expected['kind'], 'batch')
                self.assertEqual(exchanges[0]['url'], expected['url'])
                self.assertNotIn('io', expected)
                parser = Samples()
                parser.feed((fixtures.ROOT / name / exchanges[0]['body']).read_bytes().decode('utf-8'))
                self.assertEqual(parser.pairs(), pairs)
        self.assertEqual(records['placeholder']['expect']['samples'][0]['input'], '无\n')
        raw = (fixtures.ROOT / 'ordinary/body-0.html').read_bytes()
        self.assertIn(b'1 2\r\n3 4</pre>', raw)
        self.assertFalse(raw.startswith(b'\xef\xbb\xbf'))
        self.assertEqual(records['malformed-limits']['expect']['limits'], {})
        self.assertEqual(records['fast-time']['expect']['limits']['time_ms'], 25)
        self.assertEqual(len(records['pairs-64']['expect']['samples']), 64)

    def test_private_builder_and_registries(self):
        with TemporaryDirectory(prefix='.dotcpp-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'dotcpp/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n", encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertIn('dotcpp/ordinary/body-0.html', files)
        for path in ['src/names.rs', 'src/sites/mod.rs', 'src/sites/adapter.rs', 'src/sites/fixtures.rs',
                     'src/sites/tests.rs', 'src/sites/recognized.rs', 'src/cli.rs', 'src/ui/format.rs',
                     'src/http/test_hooks.rs', 'tests/http_tls_fixtures.py', 'scripts/live_smoke.py',
                     'tests/cli_fetch/from_html.rs', 'src/workspace/layout/tests.rs', 'book/src/sites-table.md']:
            self.assertIn('dotcpp', (REPO / path).read_text(encoding='utf-8'), path)
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('tests/fixtures/sites/dotcpp/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
