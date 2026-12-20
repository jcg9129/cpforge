"""Offline SPOJ fixture reproducibility, request accounting and byte checks."""
from html.parser import HTMLParser
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import spoj_fixtures as fixtures

REPO = Path(__file__).resolve().parent.parent


class Blocks(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.blocks = []
        self.current = None

    def handle_starttag(self, tag, attrs):
        if tag == 'pre':
            self.current = ''
        elif tag == 'br' and self.current is not None:
            self.current += '\n'

    def handle_endtag(self, tag):
        if tag == 'pre' and self.current is not None:
            self.blocks.append(self.current)
            self.current = None

    def handle_data(self, data):
        if self.current is not None:
            self.current += data


class SpojFixtures(unittest.TestCase):
    def test_rebuild_preserves_all_bytes(self):
        with tempfile.TemporaryDirectory(prefix='.spoj-fixtures-', dir=REPO) as temporary:
            root = Path(temporary)
            with patch.object(fixtures, 'ROOT', root):
                fixtures.main()
            actual = {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}
        expected = {p.relative_to(fixtures.ROOT): p.read_bytes() for p in fixtures.ROOT.rglob('*') if p.is_file()}
        self.assertEqual(actual, expected)
        self.assertIn(b'\r\n', expected[Path('canonical-bytes') / 'body-0.html'])

    def test_records_and_request_accounting(self):
        cases = sorted(fixtures.ROOT.glob('*/case.toml'))
        self.assertGreaterEqual(len(cases), 60)
        for path in cases:
            with self.subTest(case=path.parent.name):
                record = tomllib.loads(path.read_text(encoding='utf-8'))
                self.assertEqual(record['adapter'], 'spoj')
                self.assertEqual(record['selection'], 'problem')
                exchanges = record.get('exchange', [])
                expected = record['expect']
                if path.parent.name.startswith('unsupported-'):
                    self.assertEqual(exchanges, [])
                    self.assertEqual(expected['failure'], 'unsupported')
                    continue
                self.assertEqual(len(exchanges), 1)
                self.assertEqual(exchanges[0]['url'], fixtures.URL)
                self.assertEqual(exchanges[0].get('method', 'GET'), 'GET')
                self.assertTrue((path.parent / exchanges[0]['body']).is_file())
                if 'failure' in expected:
                    continue
                self.assertEqual(expected['identity'], 'spoj:TEST')
                pairs = [(s['input'], s['answer']) for s in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                for pair in pairs:
                    for side in pair:
                        self.assertNotIn('\r', side)
                        self.assertTrue(not side or side.endswith('\n'))
                if expected['kind'] == 'interactive':
                    self.assertEqual(pairs, [])
                    self.assertIn('interactive_samples_skipped', expected['warnings'])
                elif not pairs:
                    self.assertIn('no_samples', expected['warnings'])
                    self.assertIn('samples_unparsed', expected['warnings'])

    def test_whitespace_vectors_have_independent_expected_bytes(self):
        body = (fixtures.ROOT / 'canonical-bytes' / 'body-0.html').read_bytes()
        parser = Blocks()
        parser.feed(body.decode('utf-8').replace('\r\n', '\n').replace('\r', '\n'))
        self.assertEqual(len(parser.blocks), 2)
        input_text = parser.blocks[0].replace('\r', '\n').replace('\u00a0', ' ')
        self.assertIn('  A\t & B\nC\nD  \n', input_text)
        record = tomllib.loads((fixtures.ROOT / 'canonical-bytes' / 'case.toml').read_text(encoding='utf-8'))
        self.assertEqual(record['expect']['samples'], [{'input': '  A\t & B\nC\nD  \n', 'answer': ' λ  \n'}])
        four = tomllib.loads((fixtures.ROOT / 'four-blocks' / 'case.toml').read_text(encoding='utf-8'))
        self.assertEqual(four['expect']['samples'], [{'input': '8 9\n', 'answer': '17\n'},
                                                    {'input': '4 6\n', 'answer': '10\n'}])


if __name__ == '__main__':
    unittest.main()
