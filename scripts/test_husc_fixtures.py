"""Offline HUSC fixture reproducibility, sample bytes, request bounds and integration."""
from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import re
import tomllib
import unittest
import husc_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    """Independent HTML text extraction, including br, NBSP and pre's first LF."""
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.sides = []
        self.active = False

    def handle_starttag(self, tag, attrs):
        if tag == 'pre':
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


class HuscFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8')) for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_byte_identical(self):
        with TemporaryDirectory(prefix='.husc-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_samples_and_canonical_request_counts(self):
        records = self.records()
        required = {'ordinary', 'unnumbered', 'decimal-dot', 'fractional-time', 'compact-time', 'memory-512m',
                    'english-limits', 'time-sub-ms', 'memory-fraction', 'missing-time_ms', 'missing-memory_bytes',
                    'duplicate-time_ms', 'duplicate-memory_bytes', 'pdf-only-script', 'pdf-only-attribute',
                    'pdf-only-comment', 'missing-statement', 'pre-inside-head', 'output-first', 'wrong-number',
                    'two-inputs', 'mixed-numbering', 'missing-pre', 'interactive', 'http-404', 'login-redirect',
                    'other-problem-redirect', 'unsupported-contest', 'unsupported-contest-descendant',
                    'unsupported-pdf', 'unsupported-pdfdata', 'unsupported-submit', 'unsupported-uppercase',
                    'unsupported-hyphen', 'unsupported-long-code', 'canonical-bytes', 'samples-64', 'samples-65'}
        self.assertTrue(required <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'husc')
                exchanges = record.get('exchange', [])
                self.assertEqual(len(exchanges), 0 if name.startswith('unsupported-') else 1)
                for exchange in exchanges:
                    self.assertEqual(exchange['url'], fixtures.URL)
                expected = record['expect']
                if 'failure' in expected:
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertEqual(expected['identity'], 'husc:sum1')
                self.assertEqual(expected['url'], fixtures.URL)
                self.assertNotIn('io', expected)  # standard I/O is supplied by the Rust parser
                if name in ['interactive', 'outside-statement']:
                    self.assertEqual(pairs, [])
                    continue
                parser = Samples()
                with (fixtures.ROOT / name / exchanges[0]['body']).open(encoding='utf-8', newline='') as source:
                    parser.feed(source.read())
                self.assertEqual(parser.pairs(), pairs)
        self.assertEqual(records['ordinary']['expect']['limits'], {'time_ms': 3000, 'memory_bytes': 256 << 20})
        self.assertEqual(records['fractional-time']['expect']['limits']['time_ms'], 1500)
        self.assertEqual(records['compact-time']['expect']['limits']['time_ms'], 1000)
        self.assertEqual(records['english-limits']['expect']['limits']['memory_bytes'], 512 << 20)
        self.assertEqual(len(records['samples-64']['expect']['samples']), 64)
        for name in ['pdf-only-script', 'pdf-only-attribute', 'pdf-only-comment']:
            self.assertEqual(records[name]['expect'], {'failure': 'unsupported', 'reason': 'statement_attachment'})
            self.assertEqual(len(records[name]['exchange']), 1)
        self.assertIn(b'\r\n', (fixtures.ROOT / 'canonical-bytes/body-0.html').read_bytes())

    def test_private_builder_and_registries(self):
        with TemporaryDirectory(prefix='.husc-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'husc/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n",
                encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertIn('husc/ordinary/body-0.html', files)
        for path in ['src/names.rs', 'src/sites/mod.rs', 'src/sites/adapter.rs', 'src/sites/fixtures.rs',
                     'src/sites/tests.rs', 'src/sites/recognized.rs', 'src/cli.rs', 'src/ui/format.rs',
                     'tests/cli_fetch.rs', 'tests/layout_support/mod.rs', 'src/submit.rs', 'src/submit/tests.rs',
                     'tests/cli_fetch/from_html.rs', 'src/workspace/layout/tests.rs', 'book/src/sites-table.md',
                     'docs/contracts/sites.md', 'docs/contracts/storage.md', 'docs/commands.md', 'README.md', 'ROADMAP.md']:
            self.assertIn('husc', (REPO / path).read_text(encoding='utf-8'), path)
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('"coder.husc.edu.vn"', array[2])
        self.assertIn('DNS:coder.husc.edu.vn', (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8'))
        self.assertIn('tests/fixtures/sites/husc/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
