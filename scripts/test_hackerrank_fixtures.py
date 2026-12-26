"""Offline HackerRank edge-fixture reproducibility, bytes and delivery checks."""
from html.parser import HTMLParser
import json
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch
from urllib.parse import unquote

import docs_sites
import hackerrank_fixtures as fixtures
import live_smoke
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


def detail(source):
    encoded = re.search(r'<script id="initialData">(.*?)</script>', source, re.S)[1]
    return json.loads(unquote(encoded, encoding='utf-8', errors='strict'))['community']['challenges']['challenge']['master/synthetic-table']['detail']


class Pres(HTMLParser):
    """Independent HTML extraction for the deliberately small sample fixtures."""
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.current = None
        self.blocks = []

    def handle_starttag(self, tag, attrs):
        if tag == 'pre':
            self.current = ''

    def handle_endtag(self, tag):
        if tag == 'pre':
            self.blocks.append(self.current)
            self.current = None

    def handle_data(self, text):
        if self.current is not None:
            self.current += text


class HackerRankFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.hackerrank-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_exact_input_column_and_pygments_bytes(self):
        records = self.records()
        for name in ['stdin-function', 'assignment-input', 'pygments-pre', 'two-numbered-samples']:
            with self.subTest(case=name):
                record = records[name]
                source = (fixtures.ROOT / name / 'body-0.html').read_text(encoding='utf-8')
                data = detail(source)
                self.assertEqual(data['name'], record['expect']['title'])
                self.assertEqual(record['expect']['limits'], {})
                self.assertFalse(record['expect']['availability']['time_ms'])
                self.assertFalse(record['expect']['availability']['memory_bytes'])
                parser = Pres()
                parser.feed(data['body_html'])
                # The first pre is an unmarked statement example.
                sides = parser.blocks[1:]
                if name == 'stdin-function':
                    self.assertEqual(sides, ['STDIN     Function\n-----     --------\nred blue  value = red blue\n7         count = 7', 'done  '])
                    self.assertEqual(record['expect']['samples'], [{'input': 'red blue\n7\n', 'answer': 'done  \n'}])
                elif name == 'assignment-input':
                    self.assertEqual(sides[0], 'a = 2\nword = red blue')
                    self.assertEqual(record['expect']['samples'], [])
                    self.assertEqual(record['expect']['warnings'], ['samples_unparsed', 'no_samples'])
                else:
                    canonical = []
                    for side in sides:
                        side = side.replace('\r\n', '\n').replace('\r', '\n')
                        canonical.append(side if not side or side.endswith('\n') else side + '\n')
                    self.assertEqual(canonical, [side for pair in record['expect']['samples'] for side in (pair['input'], pair['answer'])])

    def test_canonical_requests_and_early_refusals(self):
        records = self.records()
        self.assertEqual(len(records), 14)
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'hackerrank')
                exchanges = record.get('exchange', [])
                if name in ['contest-challenge', 'contest', 'contest-list']:
                    self.assertEqual(exchanges, [])
                    self.assertEqual(record['expect']['failure'], 'unsupported')
                    self.assertEqual(record['expect']['reason'], 'no_parser' if name == 'contest-challenge' else 'contest_no_parser')
                    continue
                self.assertEqual(len(exchanges), 1)
                self.assertEqual(exchanges[0]['url'], fixtures.URL)
                self.assertFalse(exchanges[0]['conditional'])
                self.assertEqual(exchanges[0].get('method', 'GET'), 'GET')
                self.assertNotIn('/rest/', exchanges[0]['url'])
        for name in ['auth-login', 'login']:
            self.assertEqual(records[name]['expect']['failure'], 'auth_required')
        for name in ['not-found-page', 'http-404']:
            self.assertEqual(records[name]['expect']['failure'], 'not_found')
        for name in ['missing-initial-data', 'invalid-json', 'other-slug']:
            self.assertEqual(records[name]['expect'], {'failure': 'unrecognized', 'reason': 'markers'})

    def test_private_packaging_and_registries_without_live_smoke(self):
        with TemporaryDirectory(prefix='.hackerrank-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'hackerrank/stdin-function'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'stdin-function').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n", encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            self.assertIn('hackerrank/stdin-function/body-0.html', site_fixtures.validate(archive, lock))
        self.assertIn('| `hackerrank` | `' + fixtures.URL, docs_sites.table())
        self.assertFalse(any(problem.adapter == 'hackerrank' for problem in live_smoke.PROBLEMS))
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('"www.hackerrank.com"', array[2])
        self.assertIn('DNS:www.hackerrank.com,', (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8'))
        self.assertIn('tests/fixtures/sites/hackerrank/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
