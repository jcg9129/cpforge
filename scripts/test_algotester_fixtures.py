"""Offline Algotester fixture bytes, canonical requests and registry integration."""
from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import re
import tomllib
import unittest
import algotester_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Cells(HTMLParser):
    """Independent descendant text/entity/br extraction for valid sample cells."""
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.sides = []
        self.active = False

    def handle_starttag(self, tag, attrs):
        if tag == 'td':
            self.active = True
            self.sides.append('')
        elif tag == 'br' and self.active:
            self.sides[-1] += '\n'

    def handle_data(self, data):
        if self.active:
            self.sides[-1] += data

    def handle_endtag(self, tag):
        if tag == 'td':
            self.active = False

    def pairs(self):
        sides = []
        for text in self.sides:
            text = text.replace('\r\n', '\n').replace('\r', '\n').replace('\xa0', ' ')
            if text and not text.endswith('\n'):
                text += '\n'
            sides.append(text)
        assert len(sides) % 2 == 0
        return list(zip(sides[::2], sides[1::2]))


class AlgotesterFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8')) for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_byte_identical(self):
        with TemporaryDirectory(prefix='.algotester-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_required_cases_and_sample_bytes(self):
        records = self.records()
        required = {'ordinary', 'uk-input', 'editor-input', 'uk-editor-input', 'other-language', 'fractional-limits',
                    'malformed-limits', 'missing-limits', 'not-found', 'not-found-collapsed', 'not-found-message',
                    'no-markers', 'missing-output', 'mismatched-suffix', 'no-samples', 'interactive',
                    'login-redirect', 'contest', 'contest-problem', 'samples-64', 'samples-65',
                    'canonical-bytes', 'memory-mb', 'memory-kib', 'sample-hints-ignored', 'title-over-1024'}
        self.assertTrue(required <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'algotester')
                exchanges = record.get('exchange', [])
                self.assertEqual(len(exchanges), 0 if (name.startswith('unsupported-') and name != 'unsupported-charset') or name in ['contest', 'contest-problem'] else 1)
                for exchange in exchanges:
                    self.assertEqual(exchange['url'], fixtures.URL)
                expected = record['expect']
                if 'failure' in expected:
                    continue
                self.assertEqual(expected['identity'], 'algotester:40500')
                self.assertEqual(expected['url'], fixtures.URL)
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                if name == 'interactive':
                    self.assertEqual(pairs, [])
                    continue
                parser = Cells()
                parser.feed((fixtures.ROOT / name / exchanges[0]['body']).read_text(encoding='utf-8'))
                self.assertEqual(parser.pairs(), pairs)
        self.assertEqual(records['fractional-limits']['expect']['limits'], {'time_ms': 1500, 'memory_bytes': 512 << 20})
        self.assertEqual(records['canonical-bytes']['expect']['samples'], [{'input': '  a &\nb\nc\nd\n\n', 'answer': ''}])
        self.assertIn(b'&#13;&#10;', (fixtures.ROOT / 'ordinary/body-0.html').read_bytes())
        self.assertEqual(records['sample-hints-ignored']['expect']['warnings'], [])
        for name in ['contest', 'contest-problem']:
            self.assertEqual(records[name]['expect'], {'failure': 'unsupported', 'reason': 'contest_no_parser'})

    def test_private_builder_and_registries(self):
        with TemporaryDirectory(prefix='.algotester-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'algotester/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n",
                encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            self.assertIn('algotester/ordinary/body-0.html', site_fixtures.validate(archive, lock))
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        count, hosts = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S).groups()
        self.assertEqual(int(count), len(re.findall(r'"[^"]+"', hosts)))
        self.assertIn('"algotester.com"', hosts)
        self.assertIn('DNS:algotester.com', (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8'))
        self.assertIn('tests/fixtures/sites/algotester/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
