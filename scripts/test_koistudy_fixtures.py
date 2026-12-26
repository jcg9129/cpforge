"""Offline KOI Study fixture reproducibility, independent samples and registries."""
from html.parser import HTMLParser
import json
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

import koistudy_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Statement(HTMLParser):
    def __init__(self):
        super().__init__()
        self.active = False
        self.data = ''

    def handle_starttag(self, tag, attrs):
        self.active = tag == 'script' and dict(attrs).get('id') == 'prob-data'

    def handle_endtag(self, tag):
        if tag == 'script':
            self.active = False

    def handle_data(self, text):
        if self.active:
            self.data += text

    def pairs(self):
        ex = json.loads(self.data)['ex'].replace('\r\n', '\n').replace('\r', '\n')
        blocks = re.split(r'^(입력|출력|설명)$', ex, flags=re.M)
        sides = []
        for marker, text in zip(blocks[1::2], blocks[2::2]):
            if marker == '설명':
                continue
            lines = text.removeprefix('\n').split('\n')
            while lines and not lines[-1].strip():
                lines.pop()
            sides.append((marker, '\n'.join(lines) + '\n'))
        self.assert_order(sides)
        return [(a[1], b[1]) for a, b in zip(sides[::2], sides[1::2])]

    @staticmethod
    def assert_order(sides):
        assert len(sides) % 2 == 0
        assert all(side[0] == ('입력' if i % 2 == 0 else '출력') for i, side in enumerate(sides))


class KoiStudyFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8')) for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_byte_identical(self):
        with TemporaryDirectory(prefix='.koistudy-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_sample_bytes_and_request_bounds(self):
        records = self.records()
        self.assertTrue({'ordinary', 'two-pairs', 'explanation', 'no-input', 'crlf', 'inline-title',
                         'malformed-limits', 'missing-data', 'invalid-json', 'empty-ex', 'output-first',
                         'auth-403', 'not-found', 'login-redirect', 'reordered-www', 'listing', 'contest'} <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'koistudy')
                expected = record['expect']
                exchanges = record.get('exchange', [])
                self.assertEqual(len(exchanges), 0 if expected.get('failure') == 'unsupported' else 1)
                for exchange in exchanges:
                    self.assertRegex(exchange['url'], r'^https://koistudy\.net/prob_page\?NO=[1-9][0-9]{0,6}$')
                if 'failure' in expected:
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(set(pairs)), len(pairs))
                self.assertEqual(expected['identity'], 'koistudy:' + expected['url'].split('NO=')[1])
                self.assertEqual(expected['kind'], 'batch')
                self.assertEqual(exchanges[0]['url'], expected['url'])
                parser = Statement()
                parser.feed((fixtures.ROOT / name / exchanges[0]['body']).read_text(encoding='utf-8'))
                self.assertEqual(parser.pairs(), pairs)
        self.assertEqual(records['no-input']['expect']['samples'][0]['input'], '없음\n')
        self.assertEqual(len((fixtures.ROOT / 'not-found/body-0.html').read_bytes()), 36)
        self.assertEqual(len((fixtures.ROOT / 'auth-403/body-0.html').read_bytes()), 71)
        self.assertEqual(len(records['pairs-64']['expect']['samples']), 64)
        self.assertIn(b'\\r\\n', (fixtures.ROOT / 'crlf/body-0.html').read_bytes())
        self.assertEqual(records['malformed-limits']['expect']['limits'], {})
        self.assertEqual(records['output-first']['expect'], {'failure': 'parser_failure', 'reason': 'pairing'})

    def test_private_builder_and_registries(self):
        with TemporaryDirectory(prefix='.koistudy-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'koistudy/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n", encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            self.assertIn('koistudy/ordinary/body-0.html', site_fixtures.validate(archive, lock))
        for path in ['src/names.rs', 'src/sites/mod.rs', 'src/sites/adapter.rs', 'src/sites/fixtures.rs',
                     'src/sites/tests.rs', 'src/sites/recognized.rs', 'src/cli.rs', 'src/ui/format.rs',
                     'src/http/test_hooks.rs', 'tests/http_tls_fixtures.py', 'scripts/live_smoke.py',
                     'tests/cli_fetch/from_html.rs', 'src/workspace/layout/tests.rs', 'book/src/sites-table.md']:
            self.assertIn('koistudy', (REPO / path).read_text(encoding='utf-8'), path)
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('tests/fixtures/sites/koistudy/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
