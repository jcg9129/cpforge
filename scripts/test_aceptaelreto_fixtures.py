"""Offline reproducibility, independent sample bytes, and adapter registration."""
from decimal import Decimal
from html.parser import HTMLParser
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
import re
import tomllib
import unittest
import aceptaelreto_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parent.parent


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.in_pre = False
        self.blocks = []

    def handle_starttag(self, tag, attrs):
        if tag == 'pre':
            self.in_pre = True
            self.blocks.append('')
        if tag == 'br' and self.in_pre:
            self.blocks[-1] += '\n'

    def handle_data(self, data):
        if self.in_pre:
            self.blocks[-1] += data

    def handle_endtag(self, tag):
        if tag == 'pre':
            self.in_pre = False

    def samples(self):
        blocks = []
        for block in self.blocks:
            block = block.replace('\r\n', '\n').replace('\r', '\n').replace('\xa0', ' ')
            if block.startswith('\n'):  # HTML5's one LF immediately after pre.
                block = block[1:]
            blocks.append(block if not block or block.endswith('\n') else block + '\n')
        return list(zip(blocks[::2], blocks[1::2]))


class AceptaelretoFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.aceptaelreto-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_samples_limits_and_request_counts(self):
        records = self.records()
        self.assertTrue({'ordinary', 'time-range', 'decimal-comma', 'canonical-bytes',
                         'unknown-id', 'no-markers', 'missing-sampleOut', 'two-pre-input',
                         'reordered-query', 'static-input', 'www-input', 'volume', 'category',
                         'repeated-id', 'login-redirect'} <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'aceptaelreto')
                expected = record['expect']
                exchanges = record.get('exchange', [])
                if 'failure' in expected:
                    refused = expected['failure'] == 'unsupported' and expected['reason'] in ('url', 'contest_no_parser')
                    self.assertEqual(len(exchanges), 0 if refused else 1)
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), 1)
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertRegex(expected['identity'], r'^aceptaelreto:[1-9][0-9]{2,5}$')
                native = expected['identity'].split(':')[1]
                self.assertEqual(expected['url'], fixtures.URL.replace('100', native))
                self.assertEqual(len(exchanges), 2 if name == 'same-id-redirect' else 1)
                self.assertEqual(exchanges[0]['url'], expected['url'])
                source = (fixtures.ROOT / name / exchanges[-1]['body']).read_text(encoding='utf-8')
                parser = Samples()
                parser.feed(source)
                self.assertEqual(parser.samples(), pairs)
                for field, pattern, scale in [('time_ms', r'Tiempo máximo: ([0-9]+(?:,[0-9]+)?(?:-[0-9]+(?:,[0-9]+)?)?) s</small>', 1000),
                                              ('memory_bytes', r'Memoria máxima: ([0-9]+) KiB</small>', 1024)]:
                    if field in expected['limits']:
                        numbers = re.search(pattern, source)[1].split('-')
                        self.assertEqual(max(Decimal(n.replace(',', '.')) * scale for n in numbers), expected['limits'][field])
        self.assertEqual(records['decimal-comma']['expect']['limits']['time_ms'], 500)
        self.assertEqual(records['time-range']['expect']['limits']['time_ms'], 2000)
        self.assertEqual(records['ordinary']['expect']['limits']['memory_bytes'], 65536 * 1024)
        for name in ['potw', 'reordered-query', 'www-input', 'static-input']:
            self.assertEqual(records[name]['expect']['identity'], 'aceptaelreto:100')
            self.assertEqual(records[name]['exchange'][0]['url'], fixtures.URL)

    def test_shared_builder_and_registration(self):
        with TemporaryDirectory(prefix='.aceptaelreto-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'aceptaelreto/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                "source_url='" + fixtures.URL + "'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n",
                encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertIn('aceptaelreto/ordinary/body-0.html', files)
        for path in ['src/names.rs', 'src/sites/fixtures.rs', 'src/sites/tests.rs', 'src/cli.rs',
                     'src/ui/format.rs', 'src/http/test_hooks.rs', 'tests/http_tls_fixtures.py',
                     'scripts/live_smoke.py', 'tests/cli_fetch/from_html.rs']:
            self.assertIn('aceptaelreto', (REPO / path).read_text(encoding='utf-8'), path)


if __name__ == '__main__':
    unittest.main()
