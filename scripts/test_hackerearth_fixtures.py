"""Offline HackerEarth reproducibility, independent bytes and delivery checks."""
from html.parser import HTMLParser
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

import hackerearth_fixtures as fixtures
import live_smoke
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class Samples(HTMLParser):
    """Independent extraction; ignore the explanation and preserve sample spaces."""
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.heading = None
        self.examples = False
        self.current = None
        self.sides = []
        self.div_depth = 0
        self.statement_depth = None

    def handle_starttag(self, tag, attrs):
        if tag == 'div':
            self.div_depth += 1
            if {'prose', 'prose-sm'} <= set(dict(attrs).get('class', '').split()):
                self.statement_depth = self.div_depth
        if self.statement_depth is not None:
            return
        if tag in ('h1', 'h2', 'h3', 'h4', 'h5', 'h6'):
            self.heading = ''
        if tag == 'pre' and self.examples and 'whitespace-pre-wrap' in dict(attrs).get('class', '').split():
            self.current = ''
        if tag == 'br' and self.current is not None:
            self.current += '\n'

    def handle_data(self, text):
        if self.current is None and self.statement_depth is None and text.strip().lower().rstrip(':') in ('explanation', 'sample explanation'):
            self.examples = False
        if self.heading is not None:
            self.heading += text
        if self.current is not None:
            self.current += text

    def handle_endtag(self, tag):
        if tag == 'div':
            if self.statement_depth == self.div_depth:
                self.statement_depth = None
            self.div_depth -= 1
        if self.statement_depth is not None:
            return
        if tag in ('h1', 'h2', 'h3', 'h4', 'h5', 'h6') and self.heading is not None:
            text = ' '.join(self.heading.split())
            if text in ('Example', 'Examples'):
                self.examples = True
            elif text not in ('Input', 'Output'):
                self.examples = False
            self.heading = None
        if tag == 'pre' and self.current is not None:
            text = self.current
            if text.startswith('\n'):
                text = text[1:]
            text = text.replace('\xa0', ' ')
            if text and not text.endswith('\n'):
                text += '\n'
            self.sides.append(text)
            self.current = None


class HackerEarthFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_byte_identical(self):
        with TemporaryDirectory(prefix='.hackerearth-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_matrix_and_independent_sample_bytes(self):
        records = self.records()
        required = {'ordinary', 'practice-path', 'input-format-colon-outside',
                    'input-short-colon-inside', 'input-short-colon-outside', 'mathjax-plain',
                    'crlf-entities', 'two-pairs', 'no-examples', 'output-first', 'approximate',
                    'http-404', 'login-path', 'login-query', 'different-slug', 'different-k',
                    'challenge-problem', 'contest', 'contest-problems', 'samples-64', 'samples-65'}
        self.assertTrue(required <= records.keys())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'hackerearth')
                expected = record['expect']
                exchanges = record.get('exchange', [])
                self.assertTrue(not exchanges or exchanges[0]['url'] == expected.get('url', fixtures.URL))
                for exchange in exchanges:
                    body = (fixtures.ROOT / name / exchange['body']).read_bytes()
                    body.decode('utf-8', errors='strict')
                    self.assertNotIn('login', exchange['url'])
                if 'failure' in expected:
                    continue
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertLessEqual(len(pairs), 64)
                if expected['kind'] == 'interactive':
                    self.assertEqual(pairs, [])
                    continue
                # read_bytes avoids universal-newline translation before we test it.
                body = (fixtures.ROOT / name / exchanges[-1]['body']).read_bytes().decode('utf-8')
                parser = Samples()
                parser.feed(body.replace('\r\n', '\n').replace('\r', '\n'))
                self.assertEqual(parser.sides, [side for pair in pairs for side in pair])
        self.assertIn(b'\r\n', (fixtures.ROOT / 'crlf-entities/body-0.html').read_bytes())
        self.assertEqual(records['approximate']['expect']['warnings'], ['multiple_answers_hint'])
        self.assertEqual(records['output-first']['expect'], {'failure': 'parser_failure', 'reason': 'pairing'})

    def test_redirect_identity_and_early_refusals(self):
        records = self.records()
        for name in ('ordinary', 'practice-path'):
            exchanges = records[name]['exchange']
            self.assertEqual([e['url'] for e in exchanges], [fixtures.URL, fixtures.PRACTICE])
            self.assertEqual([e['status'] for e in exchanges], [307, 200])
        for status in (301, 302, 307, 308):
            record = records[f'practice-redirect-{status}']
            self.assertEqual(len(record['exchange']), 1)
            self.assertEqual(record['expect'], {'failure': 'not_found', 'reason': ''})
        for name in ('login-path', 'login-query', 'login-query-encoded'):
            self.assertEqual(len(records[name]['exchange']), 1)
            self.assertEqual(records[name]['expect']['failure'], 'auth_required')
        for name in ('different-slug', 'different-legacy-slug', 'different-k'):
            self.assertEqual(len(records[name]['exchange']), 1)
            self.assertEqual(records[name]['expect'], {'failure': 'unrecognized', 'reason': 'redirect'})
        for name, reason in [('challenge-problem', 'no_parser'), ('challenge-approximate', 'no_parser'),
                             ('contest', 'contest_no_parser'), ('contest-problems', 'contest_no_parser')]:
            self.assertNotIn('exchange', records[name])
            self.assertEqual(records[name]['expect'], {'failure': 'unsupported', 'reason': reason})

    def test_private_delivery_tls_and_rotation(self):
        with TemporaryDirectory(prefix='.hackerearth-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'hackerearth/ordinary'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'ordinary').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\nstripped='synthetic'\nreview_date='2026-12-26'\n",
                encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertIn('hackerearth/ordinary/body-1.html', files)
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('"www.hackerearth.com"', array[2])
        self.assertIn('DNS:www.hackerearth.com', (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8'))
        self.assertIn('tests/fixtures/sites/hackerearth/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))
        problem = next(p for p in live_smoke.PROBLEMS if p.adapter == 'hackerearth')
        self.assertEqual(problem.max_requests, 2)
        self.assertEqual(problem.wire_hosts, ('www.hackerearth.com',))
        groups = [live_smoke.select_problems(week=i) for i in (1, 2, 3)]
        self.assertEqual(set.union(*(set(g) for g in groups)), set(live_smoke.PROBLEMS))
        for group in groups:
            self.assertLessEqual(sum(p.max_requests for p in group), 24)


if __name__ == '__main__':
    unittest.main()
