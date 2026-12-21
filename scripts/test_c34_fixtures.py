"""Offline C34 fixture reproducibility and independent JSON/sample checks."""
import json
from html.parser import HTMLParser
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch

import c34_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parent.parent


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


def normalize(text):
    text = text.replace('\r\n', '\n').replace('\r', '\n').replace('\u00a0', ' ')
    return text + ('\n' if text and not text.endswith('\n') else '')


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.current = None
        self.samples = []

    def handle_starttag(self, tag, attrs):
        if tag == 'pre' and 'sample-testdata' in dict(attrs).get('class', '').split():
            self.current = ''
        elif tag == 'br' and self.current is not None:
            self.current += '\n'

    def handle_data(self, data):
        if self.current is not None:
            self.current += data

    def handle_endtag(self, tag):
        if tag == 'pre' and self.current is not None:
            self.samples.append(normalize(self.current))
            self.current = None


class C34Fixtures(unittest.TestCase):
    def test_rebuild_is_byte_identical(self):
        with tempfile.TemporaryDirectory(prefix='.c34-', dir=REPO / 'tests') as temporary:
            root = Path(temporary)
            with patch.object(fixtures, 'ROOT', root):
                fixtures.main()
            expected = {}
            for site in fixtures.SITES:
                expected.update({Path(site) / k: v for k, v in tree(fixtures.ROOT / site).items()})
            self.assertEqual(tree(root), expected)

    def test_case_matrix_requests_and_distinct_canonical_samples(self):
        required = {'ordinary', 'three-pairs', 'zero-pairs', 'http-404', 'identity-mismatch', 'challenge-200', 'title-empty', 'limits-zero', 'limits-invalid', 'samples-65', 'canonical-bytes'}
        for site, (_, canonical, request, _) in fixtures.SITES.items():
            paths = list((fixtures.ROOT / site).glob('*/case.toml'))
            self.assertTrue(required <= {p.parent.name for p in paths})
            for path in paths:
                with self.subTest(site=site, case=path.parent.name):
                    record = tomllib.loads(path.read_text(encoding='utf-8'))
                    exchanges = record.get('exchange', [])
                    self.assertEqual(len(exchanges), 0 if path.parent.name == 'contest-no-parser' else 1)
                    for e in exchanges:
                        self.assertEqual(e['url'], request)
                        self.assertTrue((path.parent / e['body']).is_file())
                    expected = record['expect']
                    if 'failure' in expected:
                        continue
                    self.assertEqual(expected['url'], canonical)
                    pairs = [(p['input'], p['answer']) for p in expected['samples']]
                    self.assertEqual(len(set(pairs)), len(pairs))
                    self.assertLessEqual(len(pairs), 64)
                    for pair in pairs:
                        for side in pair:
                            self.assertEqual(normalize(side), side)
                    if site == 'tioj':
                        parser = Samples()
                        parser.feed((path.parent / exchanges[0]['body']).read_bytes().decode().replace('\r\n', '\n').replace('\r', '\n'))
                        self.assertEqual(parser.samples, [side for pair in pairs for side in pair])
                        continue
                    body = json.loads((path.parent / exchanges[0]['body']).read_bytes())
                    if site == 'codechef':
                        entries = body.get('problemComponents', {}).get('sampleTestCases')
                        if 'samples_unparsed' in expected['warnings']:
                            self.assertEqual(pairs, [])
                            continue
                        actual = [(e['input'], e['output']) for e in entries if not e.get('isDeleted')]
                        self.assertFalse(expected['availability']['memory_bytes'])
                    else:
                        result = body['data']['result']
                        actual = list(zip(result['sampleinputs'], result['sampleoutputs']))
                    self.assertEqual(pairs, [(normalize(a), normalize(b)) for a, b in actual])

    def test_new_adapters_are_accepted_by_private_fixture_builder(self):
        with tempfile.TemporaryDirectory(prefix='.c34-builder-', dir=REPO / 'tests') as temporary:
            root = Path(temporary)
            source = root / 'source'
            for site in fixtures.SITES:
                target = source / site / 'ordinary'
                target.mkdir(parents=True)
                for p in (fixtures.ROOT / site / 'ordinary').iterdir():
                    (target / p.name).write_bytes(p.read_bytes())
                (target / 'provenance.toml').write_text('source_url="https://example.invalid/synthetic"\nretrieval_date="2026-12-21"\nstripped="invented fixture"\nreview_date="2026-12-21"\n', encoding='utf-8', newline='\n')
            data, lock = site_fixtures.build(source, '2026-12-21.0')
            self.assertEqual(lock['cases'], 3)
            self.assertTrue(data)


if __name__ == '__main__':
    unittest.main()
