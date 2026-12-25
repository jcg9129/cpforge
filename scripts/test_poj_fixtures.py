"""Offline POJ fixture reproducibility, independent samples and registry checks."""
from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import tomllib
import unittest
import poj_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parent.parent


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.parts = []
        self.active = False

    def handle_starttag(self, tag, attrs):
        if tag == 'pre' and dict(attrs).get('class') == 'sio':
            self.active = True
            self.parts.append('')
        if tag == 'br' and self.active:
            self.parts[-1] += '\n'

    def handle_data(self, data):
        if self.active:
            self.parts[-1] += data

    def handle_endtag(self, tag):
        if tag == 'pre':
            self.active = False


class PojFixtures(unittest.TestCase):
    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.poj-', dir=REPO / 'tests') as temporary:
            root = Path(temporary)
            with patch.object(fixtures, 'ROOT', root):
                fixtures.main()
            self.assertEqual(tree(root), tree(fixtures.ROOT))

    def test_samples_and_transport_matrix(self):
        records = {p.parent.name: tomllib.loads(p.read_text()) for p in fixtures.ROOT.glob('*/case.toml')}
        self.assertTrue({'ordinary', 'case-time-limit', 'special-judge', 'two-numbered-pairs',
                         'missing-output', 'unquoted-uppercase', 'unknown-marker', 'no-markers',
                         'www-input', 'cid-contest', 'upgrade-redirect', 'offsite-redirect'} <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'poj')
                expected = record['expect']
                if 'failure' in expected:
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertEqual(expected['url'], fixtures.URL)
                self.assertEqual(expected['kind'], 'batch')
                if pairs:
                    parser = Samples()
                    parser.feed((fixtures.ROOT / name / record['exchange'][-1]['body']).read_text())
                    sides = [s + ('\n' if s and not s.endswith('\n') else '') for s in parser.parts]
                    self.assertEqual(list(zip(sides[::2], sides[1::2])), pairs)
        self.assertEqual(records['case-time-limit']['expect']['limits']['time_ms'], 2000)
        self.assertEqual(records['special-judge']['expect']['warnings'], ['multiple_answers_hint'])
        self.assertEqual([e['url'] for e in records['upgrade-redirect']['exchange']],
                         [fixtures.URL, fixtures.URL.replace('http:', 'https:')])

    def test_all_synthetic_expected_pairs_are_distinct(self):
        for path in (REPO / 'tests/fixtures/sites').glob('*/*/case.toml'):
            record = tomllib.loads(path.read_text())
            pairs = [(p['input'], p['answer']) for p in record.get('expect', {}).get('samples', [])
                     if 'input' in p and 'answer' in p]
            self.assertEqual(len(pairs), len(set(pairs)), str(path))

    def test_private_builder_accepts_poj(self):
        with TemporaryDirectory(prefix='.poj-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'poj/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text("source_url='http://poj.org/problem?id=1000'\nretrieval_date='2026-12-25'\nstripped='synthetic'\nreview_date='2026-12-25'\n")
            archive, lock = site_fixtures.build(source, "2026-12-25.1")
            files = site_fixtures.validate(archive, lock)
            self.assertIn('poj/ordinary/body-0.html', files)


if __name__ == '__main__':
    unittest.main()
