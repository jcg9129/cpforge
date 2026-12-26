"""Offline MatCom fixture reproducibility, packaging, bytes and registrations."""
from html.parser import HTMLParser
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

import docs_sites
import live_smoke
import matcom_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class SampleText(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.current = None
        self.samples = []
        self.tooltip = None
        self.links = []

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == 'span' and attrs.get('class') == 'text':
            self.current = ''
        if tag == 'a':
            self.links.append(attrs.get('href'))
            if attrs.get('data-toggle') == 'tooltip':
                self.tooltip = attrs.get('title')

    def handle_endtag(self, tag):
        if tag == 'span' and self.current is not None:
            self.samples.append(self.current)
            self.current = None

    def handle_data(self, text):
        if self.current is not None:
            self.current += text


class MatcomFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_byte_identical(self):
        with TemporaryDirectory(prefix='.matcom-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_synthetic_edges_and_exact_utf8_samples(self):
        records = self.records()
        self.assertEqual(len(records), 28)
        for name, record in records.items():
            self.assertEqual(record['adapter'], 'matcom')
            if name.startswith('unsupported-'):
                self.assertNotIn('exchange', record)
                self.assertEqual(record['expect'], dict(failure='unsupported', reason='url'))
                continue
            self.assertEqual(len(record['exchange']), 1)
            exchange = record['exchange'][0]
            self.assertFalse(exchange['conditional'])
            self.assertNotIn('www.', exchange['url'])
            self.assertTrue(exchange['url'].startswith(fixtures.HOST + '/'))
            raw = (fixtures.ROOT / name / exchange['body']).read_bytes()
            parser = SampleText()
            parser.feed(raw.decode('utf-8'))
            if 'samples' in record['expect']:
                self.assertIn(b'\r\n', raw)
                actual = [text.replace('\r\n', '\n').replace('\r', '\n') + '\n'
                          for text in parser.samples]
                expected = [side for pair in record['expect']['samples']
                            for side in (pair['input'], pair['answer'])]
                self.assertEqual(actual, expected)
                self.assertEqual(record['expect']['identity'], 'matcom:17')
            if name == 'no-gpp':
                self.assertNotIn('g++', parser.tooltip)
                self.assertIn('<br>', parser.tooltip)
                self.assertEqual(record['expect']['limits'], dict(time_ms=2500, memory_bytes=128 << 20))
            if name == 'empty-tooltip':
                self.assertEqual(parser.tooltip, '')
                self.assertEqual(record['expect']['limits'], {})
                self.assertEqual(record['expect']['warnings'], [])
            if name == 'malformed-selected':
                self.assertIn('g++17 (fast, lots)', parser.tooltip)
                self.assertEqual(record['expect']['warnings'], ['limits_unparsed{time_ms}', 'limits_unparsed{memory_bytes}'])
        for name in ['no-slug', 'bare-identity']:
            self.assertEqual(records[name]['exchange'][0]['url'], fixtures.HOST + '/problem/17/problem/')
        self.assertEqual(records['wrong-slug']['expect']['identity'], 'matcom:17')
        self.assertEqual(records['wrong-slug']['exchange'][0]['url'], fixtures.HOST + '/problem/17/wrong-slug/')
        for name in ['contest-order', 'contest-overview', 'contest-standing']:
            self.assertEqual(records[name]['exchange'][0]['url'], fixtures.CONTEST)
            self.assertEqual(records[name]['expect']['members'], [['B', 'matcom:90'], ['A', 'matcom:17']])
        for name, reason in [('contest-bad-label', 'label'), ('contest-foreign', 'member'),
                             ('contest-duplicate', 'duplicate'), ('missing-output', 'pairing')]:
            self.assertEqual(records[name]['expect'], dict(failure='parser_failure', reason=reason))
        self.assertEqual(records['missing-tests']['expect'], dict(failure='unrecognized', reason='markers'))
        self.assertEqual(records['http-404']['expect']['failure'], 'not_found')
        for index in (1, 2):
            self.assertEqual(records[f'login-redirect-{index}']['expect']['failure'], 'auth_required')

    def test_private_packaging_guide_and_transport_registration(self):
        with TemporaryDirectory(prefix='.matcom-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            for name in ['no-gpp', 'contest-order']:
                target = source / 'matcom' / name
                target.mkdir(parents=True)
                for path in (fixtures.ROOT / name).iterdir():
                    (target / path.name).write_bytes(path.read_bytes())
                url = self.records()[name]['input']
                (target / 'provenance.toml').write_text(
                    f"source_url='{url}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n", encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertEqual(lock['cases'], 2)
            for name in ['no-gpp', 'contest-order']:
                self.assertEqual(files[f'matcom/{name}/body-0.html'],
                                 (fixtures.ROOT / name / 'body-0.html').read_bytes())
        guide = docs_sites.table()
        self.assertIn('| `matcom` | `' + fixtures.HOST + '/problem/17/problem/', guide)
        self.assertIn('`' + fixtures.CONTEST + '`', guide)
        self.assertFalse(any(problem.adapter == 'matcom' for problem in live_smoke.PROBLEMS))
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('"matcomgrader.com"', array[2])
        self.assertIn('DNS:matcomgrader.com,', (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8'))
        self.assertIn('tests/fixtures/sites/matcom/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))
        self.assertEqual(len(list((REPO / 'tests/fixtures/sites').iterdir())), 45)


if __name__ == '__main__':
    unittest.main()
