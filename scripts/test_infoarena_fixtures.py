"""Offline reproducibility, independent cell bytes, and infoarena registration."""
from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import tomllib
import unittest
import infoarena_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parent.parent


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.example = False
        self.cell = False
        self.in_main = False
        self.div_depth = 0
        self.sides = []

    def handle_starttag(self, tag, attrs):
        if tag == 'div':
            if dict(attrs).get('id') == 'main':
                self.in_main = True
            if self.in_main:
                self.div_depth += 1
        if self.in_main and tag == 'table' and dict(attrs).get('class') == 'example':
            self.example = True
        if tag == 'td' and self.example:
            self.cell = True
            self.sides.append([''])
        if tag == 'br' and self.cell:
            self.sides[-1].append('')

    def handle_data(self, data):
        if self.cell:
            self.sides[-1][-1] += data.replace('\r', '').replace('\n', '')

    def handle_endtag(self, tag):
        if tag == 'div' and self.in_main:
            self.div_depth -= 1
            if self.div_depth == 0:
                self.in_main = False
        if tag == 'td':
            self.cell = False
        if tag == 'table':
            self.example = False

    def samples(self):
        result = []
        for side in self.sides:
            lines = [line.strip(' \t') for line in side]
            while lines and not lines[-1]:
                lines.pop()
            result.append('\n'.join(lines) + '\n')
        return list(zip(result[::2], result[1::2]))


class InfoarenaFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding="utf-8")) for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.infoarena-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_expected_samples_and_request_counts(self):
        records = self.records()
        self.assertTrue({'ordinary', 'stdio', 'comma-below', 'two-sample-rows', 'canonical-bytes',
                         'missing-time-label', 'duplicate-memory-label', 'unknown-edit',
                         'www-input', 'attachment-query', 'slug-54', 'slug-55'} <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'infoarena')
                expected = record['expect']
                exchanges = record.get('exchange', [])
                if 'failure' in expected:
                    refused_url = expected['failure'] == 'unsupported' and expected['reason'] in ('url', 'contest_no_parser')
                    self.assertEqual(len(exchanges), 0 if refused_url else 1)
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertEqual(expected['identity'], 'infoarena:' + expected['url'].rsplit('/', 1)[1])
                self.assertLessEqual(len(expected['identity'].replace(':', '-')), 64)
                self.assertEqual(expected['kind'], 'batch')
                self.assertEqual(len(exchanges), 2 if name == 'same-problem-redirect' else 1)
                self.assertEqual(exchanges[0]['url'], expected['url'])
                parser = Samples()
                parser.feed((fixtures.ROOT / name / exchanges[-1]['body']).read_text(encoding="utf-8"))
                self.assertEqual(parser.samples(), pairs)
        self.assertEqual(records['unknown-edit']['exchange'][0]['headers'][-1], ['Location', '?action=edit'])
        self.assertEqual(records['unknown-edit']['expect']['failure'], 'not_found')
        self.assertEqual(records['fast-time']['expect']['limits']['time_ms'], 25)
        self.assertEqual(records['large-memory']['expect']['limits']['memory_bytes'], 262144000)
        self.assertNotIn('io', records['stdio']['expect'])
        self.assertEqual(records['ordinary']['expect']['io'], fixtures.IO)

    def test_private_builder_and_registry(self):
        with TemporaryDirectory(prefix='.infoarena-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'infoarena/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text("source_url='https://infoarena.ro/problema/suma'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n")
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertIn('infoarena/ordinary/body-0.html', files)
        self.assertIn('"infoarena",', (REPO / 'src/names.rs').read_text(encoding="utf-8"))
        for path in ['src/sites/fixtures.rs', 'src/sites/tests.rs', 'src/cli.rs', 'src/ui/format.rs',
                     'src/http/test_hooks.rs', 'tests/http_tls_fixtures.py', 'scripts/live_smoke.py']:
            self.assertIn('infoarena', (REPO / path).read_text(encoding="utf-8"), path)


if __name__ == '__main__':
    unittest.main()
