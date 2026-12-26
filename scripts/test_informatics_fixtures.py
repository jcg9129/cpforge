"""Offline Informatics fixture reproducibility, sample bytes and delivery checks."""
from html.parser import HTMLParser
import json
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

import informatics_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    """Independent pre extraction for successful fixtures, with HTML5 pre LF."""
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.current = None
        self.sides = []

    def handle_starttag(self, tag, attrs):
        if tag == 'pre' and 'content' in dict(attrs).get('class', '').split():
            self.current = ''
        elif tag == 'br' and self.current is not None:
            self.current += '\n'

    def handle_data(self, text):
        if self.current is not None:
            self.current += text

    def handle_endtag(self, tag):
        if tag == 'pre' and self.current is not None:
            text = self.current
            if text.startswith('\n'):
                text = text[1:]
            text = text.replace('\xa0', ' ')
            if text and not text.endswith('\n'):
                text += '\n'
            self.sides.append(text)
            self.current = None


class InformaticsFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_byte_identical(self):
        with TemporaryDirectory(prefix='.informatics-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_matrix_requests_and_independent_sample_bytes(self):
        records = self.records()
        required = {'ordinary', 'view3-extra-id', 'no-limits', 'timelimit-negative',
                    'timelimit-string', 'float-error-time', 'output-only', 'empty-samples',
                    'missing-samples', 'missing-output', 'duplicate-pre', 'id-mismatch',
                    'non-json', 'error-object', 'http-404', 'login-redirect', 'challenge',
                    'canonical-bytes', 'samples-64', 'samples-65'}
        self.assertTrue(required <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'informatics')
                self.assertEqual(len(record['exchange']), 1)
                exchange = record['exchange'][0]
                self.assertEqual(exchange['url'], fixtures.API)
                self.assertEqual(exchange.get('method', 'GET'), 'GET')
                body = (fixtures.ROOT / name / exchange['body']).read_text(encoding='utf-8')
                expected = record['expect']
                if 'failure' in expected:
                    continue
                data = json.loads(body)
                self.assertEqual(data['id'], 1)
                self.assertEqual(expected['identity'], 'informatics:1')
                self.assertEqual(expected['url'], fixtures.URL)
                parser = Samples()
                parser.feed(data.get('sample_tests_html', '').replace('\r\n', '\n').replace('\r', '\n'))
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertLessEqual(len(pairs), 64)
                self.assertEqual(parser.sides, [side for pair in pairs for side in pair])
                for side in parser.sides:
                    self.assertTrue(not side or side.endswith('\n'))
        self.assertEqual(records['no-limits']['expect']['limits'], {})
        self.assertEqual(records['no-limits']['expect']['warnings'], [])
        self.assertEqual(records['output-only']['expect']['kind'], 'output_only')
        self.assertEqual(records['output-only']['expect']['warnings'], [])
        self.assertEqual(records['float-error-time']['expect']['limits']['time_ms'], 1001)
        self.assertEqual(len(records['ordinary']['expect']['samples']), 2)
        self.assertEqual(len(records['samples-64']['expect']['samples']), 64)
        self.assertIn('view3.php?id=99&chapterid=1&id=88', records['view3-extra-id']['input'])

    def test_private_builder_and_transport_registration(self):
        with TemporaryDirectory(prefix='.informatics-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'informatics/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n",
                encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertIn('informatics/ordinary/body-0.json', files)
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('"informatics.msk.ru"', array[2])
        self.assertIn('DNS:informatics.msk.ru', (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8'))
        self.assertIn('tests/fixtures/sites/informatics/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
