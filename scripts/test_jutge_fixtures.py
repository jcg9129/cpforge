"""Offline reproducibility, independent horizontal sample bytes and integration lists."""
from html.parser import HTMLParser
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

import jutge_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.stack = []
        self.horizontal = None
        self.in_pre = False
        self.blocks = []

    def handle_starttag(self, tag, attrs):
        if tag in ('meta', 'br', 'link', 'input', 'hr'):
            if tag == 'br' and self.in_pre:
                self.blocks[-1] += '\n'
            return
        self.stack.append(tag)
        if 'horizontal-view' in dict(attrs).get('class', '').split():
            self.horizontal = len(self.stack)
        if tag == 'pre' and self.horizontal is not None:
            self.in_pre = True
            self.blocks.append('')

    def handle_endtag(self, tag):
        if tag == 'pre':
            self.in_pre = False
        if len(self.stack) == self.horizontal:
            self.horizontal = None
        self.stack.pop()

    def handle_data(self, data):
        if self.in_pre:
            self.blocks[-1] += data

    def pairs(self):
        blocks = []
        for block in self.blocks:
            block = block.replace('\r\n', '\n').replace('\r', '\n').replace('\xa0', ' ')
            if block.startswith('\n'):
                block = block[1:]
            blocks.append(block if not block or block.endswith('\n') else block + '\n')
        return list(zip(blocks[::2], blocks[1::2]))


class JutgeFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.jutge-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_sample_bytes_identity_language_limits_and_requests(self):
        records = self.records()
        self.assertTrue({'ordinary', 'catalan', 'bare-identity', 'mathml', 'mathml-tex-hints',
                         'missing-output', 'no-panel', 'title-id-mismatch', 'wrong-url',
                         'no-markers', 'game', 'other-family', 'pdf', 'zip', 'competition',
                         'login-redirect', 'samples-64', 'samples-65'} <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'jutge')
                expected = record['expect']
                exchanges = record.get('exchange', [])
                if 'failure' in expected:
                    self.assertEqual(len(exchanges), 0 if expected['failure'] == 'unsupported' else 1)
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertEqual(expected['identity'], 'jutge:P10047')
                self.assertEqual(expected['limits'], {})
                self.assertFalse(expected['availability']['time_ms'])
                self.assertFalse(expected['availability']['memory_bytes'])
                self.assertFalse(any(w.startswith('limits_unparsed') for w in expected['warnings']))
                self.assertEqual(len(exchanges), 2 if name == 'same-id-redirect' else 1)
                self.assertEqual(exchanges[0]['url'], expected['url'])
                source = (fixtures.ROOT / name / exchanges[-1]['body']).read_text(encoding='utf-8')
                parser = Samples()
                parser.feed(source)
                self.assertEqual(parser.pairs(), pairs)
        self.assertEqual(records['catalan']['exchange'][0]['url'], fixtures.URL.removesuffix('en') + 'ca')
        self.assertEqual(records['bare-identity']['exchange'][0]['url'], fixtures.URL)
        self.assertEqual(len(records['ordinary']['expect']['samples']), 2)
        self.assertEqual(records['mathml']['expect']['warnings'], [])
        self.assertEqual(records['mathml-tex-hints']['expect']['warnings'], ['tolerance_hint', 'multiple_answers_hint'])

    def test_private_builder_and_registries(self):
        with TemporaryDirectory(prefix='.jutge-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'jutge/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n",
                encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            self.assertIn('jutge/ordinary/body-0.html', site_fixtures.validate(archive, lock))
        for path in ['src/names.rs', 'src/sites/mod.rs', 'src/sites/adapter.rs', 'src/sites/fixtures.rs',
                     'src/sites/tests.rs', 'src/sites/recognized.rs', 'src/cli.rs', 'src/ui/format.rs',
                     'src/http/test_hooks.rs', 'tests/http_tls_fixtures.py', 'scripts/live_smoke.py',
                     'tests/cli_fetch/from_html.rs', 'src/workspace/layout/tests.rs', 'book/src/sites-table.md']:
            self.assertIn('jutge', (REPO / path).read_text(encoding='utf-8'), path)
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('tests/fixtures/sites/jutge/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
