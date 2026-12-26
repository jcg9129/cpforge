"""Offline reproducibility, sample bytes, registrations and private delivery."""
from html.parser import HTMLParser
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

import docs_sites
import live_smoke
import site_fixtures
import toph_fixtures as fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Pres(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.current = None
        self.blocks = {}

    def handle_starttag(self, tag, attrs):
        if tag == 'pre':
            self.current = dict(attrs)['id']
            self.blocks[self.current] = ''

    def handle_endtag(self, tag):
        if tag == 'pre':
            self.current = None

    def handle_data(self, text):
        if self.current is not None:
            self.blocks[self.current] += text


class TophFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.toph-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_exact_samples_utf8_and_alias(self):
        for name in ['limit-spellings', 'malformed-limits', 'html-variant']:
            record = self.records()[name]
            raw = (fixtures.ROOT / name / 'body-0.html').read_bytes()
            self.assertIn(b'\r\n', raw)
            parser = Pres()
            parser.feed(raw.decode('utf-8'))
            sides = [s.replace('\r\n', '\n').replace('\r', '\n') + '\n' for s in parser.blocks.values()]
            self.assertEqual(sides, [s for pair in record['expect']['samples'] for s in (pair['input'], pair['answer'])])
            self.assertEqual(record['exchange'][0]['url'], fixtures.URL)
        self.assertIn('.html/', self.records()['html-variant']['input'])
        self.assertEqual(self.records()['malformed-limits']['expect']['limits'], {})

    def test_contest_and_early_failure_cases(self):
        records = self.records()
        self.assertEqual(len(records), 19)
        for name, record in records.items():
            self.assertEqual(record['adapter'], 'toph')
            exchanges = record.get('exchange', [])
            if name.startswith('robots-'):
                self.assertEqual(exchanges, [])
                self.assertEqual(record['expect'], dict(failure='unsupported', reason='url'))
                continue
            self.assertEqual(len(exchanges), 1)
            self.assertFalse(exchanges[0]['conditional'])
            self.assertEqual(exchanges[0]['url'], fixtures.CONTEST if name.startswith('contest-') else fixtures.URL)
        self.assertEqual(records['contest-three']['expect']['members'], [['A', 'toph:one'], ['B', 'toph:two'], ['C', 'toph:three']])
        self.assertEqual(records['contest-next']['expect'], dict(failure='parser_failure', reason='too_many'))
        self.assertEqual(records['contest-foreign']['expect']['reason'], 'member')
        self.assertEqual(records['contest-bad-label']['expect']['reason'], 'label')
        self.assertEqual(records['mismatched-sample-ids']['expect']['reason'], 'pairing')
        self.assertEqual(records['missing-pview']['expect'], dict(failure='unrecognized', reason='markers'))
        self.assertEqual(records['login-redirect']['expect']['failure'], 'auth_required')

    def test_private_packaging_and_registries_without_live_smoke(self):
        with TemporaryDirectory(prefix='.toph-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            for name in ['limit-spellings', 'contest-three']:
                target = source / 'toph' / name
                target.mkdir(parents=True)
                for path in (fixtures.ROOT / name).iterdir():
                    (target / path.name).write_bytes(path.read_bytes())
                url = self.records()[name]['input']
                (target / 'provenance.toml').write_text(
                    f"source_url='{url}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n", encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertIn('toph/limit-spellings/body-0.html', files)
            self.assertIn('toph/contest-three/body-0.html', files)
        self.assertIn('| `toph` | `' + fixtures.URL, docs_sites.table())
        self.assertFalse(any(problem.adapter == 'toph' for problem in live_smoke.PROBLEMS))
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('"toph.co"', array[2])
        self.assertIn('DNS:toph.co,', (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8'))
        self.assertIn('tests/fixtures/sites/toph/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
