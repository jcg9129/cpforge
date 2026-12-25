"""Offline NZOI Training fixture reproducibility, independent samples and registry checks."""
from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import tomllib
import unittest
import nzoi_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parent.parent


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    """Collect the text of each `div.highlight > pre`, in document order."""

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.parts = []
        self.active = False

    def handle_starttag(self, tag, attrs):
        if tag == 'pre':
            self.active = True
            self.parts.append('')

    def handle_data(self, data):
        if self.active:
            self.parts[-1] += data.replace('\xa0', ' ')

    def handle_endtag(self, tag):
        if tag == 'pre':
            self.active = False


class NzoiFixtures(unittest.TestCase):
    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.nzoi-', dir=REPO / 'tests') as temporary:
            root = Path(temporary)
            with patch.object(fixtures, 'ROOT', root):
                fixtures.main()
            self.assertEqual(tree(root), tree(fixtures.ROOT))

    def test_samples_and_registry(self):
        records = {p.parent.name: tomllib.loads(p.read_text(encoding="utf-8")) for p in fixtures.ROOT.glob('*/case.toml')}
        self.assertTrue({'ordinary', 'multiline-pygments', 'mathjax-tolerance', 'statement-sample-heading', 'no-samples',
                         'half-second', 'two-and-a-half-seconds', 'memory-64', 'memory-100', 'unknown-time-unit',
                         'missing-time-label', 'duplicate-memory-label', 'file-io-input', 'http-404', 'login-redirect',
                         'missing-title-box', 'sample-output-missing', 'sample-wrong-number', 'contest', 'submit-path',
                         'samples-64', 'samples-65'} <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'nzoi')
                expected = record['expect']
                if 'failure' in expected:
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertEqual(expected['url'], fixtures.URL)
                self.assertEqual(expected['kind'], 'batch')
                if pairs:
                    parser = Samples()
                    parser.feed((fixtures.ROOT / name / record['exchange'][-1]['body']).read_text(encoding="utf-8"))
                    if name == 'statement-sample-heading':
                        parser.parts = parser.parts[1:]
                    sides = [s + ('\n' if s and not s.endswith('\n') else '') for s in parser.parts]
                    self.assertEqual(list(zip(sides[::2], sides[1::2])), pairs)
        self.assertEqual(records['half-second']['expect']['limits']['time_ms'], 500)
        self.assertEqual(records['two-and-a-half-seconds']['expect']['limits']['time_ms'], 2500)
        self.assertEqual(records['memory-64']['expect']['limits']['memory_bytes'], 64 << 20)
        self.assertEqual(records['memory-100']['expect']['limits']['memory_bytes'], 100 << 20)
        self.assertEqual(records['mathjax-tolerance']['expect']['warnings'], ['tolerance_hint'])
        self.assertEqual(records['no-samples']['expect']['warnings'], ['no_samples'])
        self.assertEqual(len(records['samples-64']['expect']['samples']), 64)
        self.assertEqual(records['contest']['expect']['reason'], 'contest_no_parser')
        self.assertNotIn('exchange', records['contest'])

    def test_all_synthetic_expected_pairs_are_distinct(self):
        for path in (REPO / 'tests/fixtures/sites').glob('*/*/case.toml'):
            record = tomllib.loads(path.read_text(encoding="utf-8"))
            pairs = [(p['input'], p['answer']) for p in record.get('expect', {}).get('samples', [])
                     if 'input' in p and 'answer' in p]
            self.assertEqual(len(pairs), len(set(pairs)), str(path))

    def test_private_builder_accepts_nzoi(self):
        with TemporaryDirectory(prefix='.nzoi-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'nzoi/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text("source_url='https://train.nzoi.org.nz/problems/1040'\nretrieval_date='2026-12-25'\nstripped='synthetic'\nreview_date='2026-12-25'\n")
            archive, lock = site_fixtures.build(source, "2026-12-25.1")
            files = site_fixtures.validate(archive, lock)
            self.assertIn('nzoi/ordinary/body-0.html', files)


if __name__ == '__main__':
    unittest.main()
