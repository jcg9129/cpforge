"""Offline reproducibility and independent NTUCPC fixture checks."""
from html.parser import HTMLParser
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import ntucpc_fixtures as fixtures
import site_fixtures
from test_c34_fixtures import Samples, tree


class Anchors(HTMLParser):
    def __init__(self):
        super().__init__()
        self.links = []
        self.text = None

    def handle_starttag(self, tag, attrs):
        if tag == 'a':
            self.href = dict(attrs)['href']
            self.text = ''

    def handle_data(self, text):
        if self.text is not None:
            self.text += text

    def handle_endtag(self, tag):
        if tag == 'a':
            self.links.append((self.href, ' '.join(self.text.split())))
            self.text = None


class NtucpcFixtures(unittest.TestCase):
    def test_rebuild_is_byte_identical(self):
        with tempfile.TemporaryDirectory(dir=fixtures.ROOT.parents[2]) as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
                actual = tree(fixtures.ROOT)
            self.assertEqual(actual, tree(fixtures.ROOT))

    def test_fixture_delivery_accepts_ntucpc_and_preserves_crlf(self):
        with tempfile.TemporaryDirectory(dir=fixtures.ROOT.parents[2]) as temporary:
            source = Path(temporary) / 'source'
            target = source / 'ntucpc/crlf'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'crlf').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                'source_url="https://example.invalid/synthetic"\nretrieval_date="2026-12-25"\n'
                'stripped="invented fixture"\nreview_date="2026-12-25"\n')
            data, lock = site_fixtures.build(source, '2026-12-25.0')
            self.assertEqual(lock['cases'], 1)
            files = site_fixtures.validate(data, lock)
            self.assertEqual(files['ntucpc/crlf/body-0.html'],
                             (fixtures.ROOT / 'crlf/body-0.html').read_bytes())

    def test_request_shapes_samples_and_contest_members(self):
        cases = list(fixtures.ROOT.glob('*/case.toml'))
        self.assertGreaterEqual(len(cases), 40)
        for path in cases:
            with self.subTest(case=path.parent.name):
                doc = tomllib.loads(path.read_text(encoding="utf-8"))
                exchanges = doc.get('exchange', [])
                self.assertEqual(len(exchanges), 0 if path.parent.name.startswith('unsupported-') else 1)
                for e in exchanges:
                    self.assertEqual(e['url'], fixtures.CONTEST if doc['selection'] == 'contest' else fixtures.PROBLEM)
                expected = doc['expect']
                if 'failure' in expected:
                    continue
                body = (path.parent / exchanges[0]['body']).read_bytes().decode()
                if doc['selection'] == 'problem':
                    parser = Samples()
                    parser.feed(body.replace('\r\n', '\n'))
                    pairs = [(s['input'], s['answer']) for s in expected['samples']]
                    self.assertEqual(len(pairs), len(set(pairs)))
                    self.assertEqual(parser.samples, [side for pair in pairs for side in pair])
                    self.assertIn('Testdata Range', body)
                    self.assertEqual(expected['title'], '[Tutorial] 合成加法')
                else:
                    parser = Anchors()
                    parser.feed(body)
                    actual = []
                    for href, text in parser.links:
                        label, number, title = text.split(' ', 2)
                        self.assertRegex(label, r'^p[A-Z]{1,3}$')
                        self.assertTrue(title)
                        self.assertEqual(href, '/contests/12/problems/' + number[:-1])
                        actual.append([label[1:], 'ntucpc:' + number[:-1]])
                    self.assertEqual(actual, expected['members'])
        crlf = (fixtures.ROOT / 'crlf/body-0.html').read_bytes()
        self.assertIn(b'8 13\r\n', crlf)
        self.assertNotIn(b'\r', (fixtures.ROOT / 'ordinary/body-0.html').read_bytes())


if __name__ == '__main__':
    unittest.main()
