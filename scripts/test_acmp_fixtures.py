"""Offline reproducibility and independent decoding/sample checks for acmp."""
from html.parser import HTMLParser
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
from unittest.mock import patch
from urllib.parse import urlsplit

import acmp_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parent.parent


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


def normalize(text):
    text = text.replace('\r\n', '\n').replace('\r', '\n').replace('\u00a0', ' ')
    return text + ('\n' if text and not text.endswith('\n') else '')


class Samples(HTMLParser):
    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.in_main = False
        self.rows = []
        self.cell = None

    def handle_starttag(self, tag, attrs):
        if tag == 'table':
            self.in_main = 'main' in dict(attrs).get('class', '').split()
        if not self.in_main:
            return
        if tag == 'tr':
            self.rows.append([])
        elif tag in ('td', 'th'):
            self.cell = ''
        elif tag == 'br' and self.cell is not None:
            self.cell += '\n'

    def handle_data(self, data):
        if self.cell is not None:
            self.cell += data

    def handle_endtag(self, tag):
        if tag in ('td', 'th') and self.cell is not None:
            self.rows[-1].append(self.cell)
            self.cell = None
        elif tag == 'table':
            self.in_main = False


class AcmpFixtures(unittest.TestCase):
    def test_rebuild_is_byte_identical(self):
        with tempfile.TemporaryDirectory(prefix='.acmp-', dir=REPO / 'tests') as temporary:
            root = Path(temporary)
            with patch.object(fixtures, 'ROOT', root):
                fixtures.main()
            self.assertEqual(tree(root), tree(fixtures.ROOT))

    def test_matrix_strict_decoding_distinct_samples_and_raw_hosts(self):
        required = {'ordinary', 'three-pairs', 'zero-pairs', 'not-found-200', 'http-404',
                    'identity-mismatch', 'challenge-200', 'title-empty', 'comma-time',
                    'time-missing', 'memory-zero', 'wrong-header', 'k-out-of-order',
                    'samples-65', 'koi8-r', 'utf-8', 'canonical-bytes'}
        paths = list(fixtures.ROOT.glob('*/case.toml'))
        self.assertTrue(required <= {p.parent.name for p in paths})
        hosts_source = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        hosts = re.search(r'const FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hosts_source, re.S)
        allowed = re.findall(r'"([^"]+)"', hosts[2])
        self.assertEqual(len(allowed), int(hosts[1]))
        # All public fixtures, including acmp, must be intercepted locally.
        for path in (REPO / 'tests/fixtures/sites').glob('*/*/case.toml'):
            record = tomllib.loads(path.read_text(encoding='utf-8'))
            for exchange in record.get('exchange', []):
                self.assertIn(urlsplit(exchange['url']).hostname, allowed, str(path))
        for path in paths:
            with self.subTest(case=path.parent.name):
                record = tomllib.loads(path.read_text(encoding='utf-8'))
                self.assertEqual(len(record['exchange']), 1)
                exchange = record['exchange'][0]
                self.assertEqual(exchange['url'], fixtures.URL)
                raw = (path.parent / exchange['body']).read_bytes()
                codec = 'utf-8' if path.parent.name == 'utf-8' else 'cp1251'
                text = raw.decode(codec, errors='strict')
                self.assertEqual(raw, text.encode(codec))
                expected = record['expect']
                if 'failure' in expected:
                    continue
                self.assertEqual(expected['url'], fixtures.URL)
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertLessEqual(len(pairs), 64)
                parser = Samples()
                parser.feed(text.replace('\r\n', '\n').replace('\r', '\n'))
                rows = parser.rows
                if rows:
                    self.assertEqual(rows[0], ['№', 'INPUT.TXT', 'OUTPUT.TXT'])
                    self.assertEqual([r[0] for r in rows[1:]], [str(k) for k in range(1, len(rows))])
                self.assertEqual(pairs, [(normalize(a), normalize(b)) for _, a, b in rows[1:]])
        raw = (fixtures.ROOT / 'ordinary/body-0.html').read_bytes()
        with self.assertRaises(UnicodeDecodeError):
            raw.decode('utf-8')
        self.assertIn('charset=windows-1251', raw[:1024].decode('cp1251'))
        self.assertIn(b'\r\n', (fixtures.ROOT / 'canonical-bytes/body-0.html').read_bytes())

    def test_private_builder_preserves_legacy_bytes(self):
        with tempfile.TemporaryDirectory(prefix='.acmp-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'acmp/ordinary'
            target.mkdir(parents=True)
            for p in (fixtures.ROOT / 'ordinary').iterdir():
                (target / p.name).write_bytes(p.read_bytes())
            (target / 'provenance.toml').write_text('source_url="https://example.invalid/synthetic"\nretrieval_date="2026-12-21"\nstripped="invented fixture"\nreview_date="2026-12-21"\n', encoding='utf-8', newline='\n')
            data, lock = site_fixtures.build(source, '2026-12-21.0')
            self.assertEqual(lock['cases'], 1)
            files = site_fixtures.validate(data, lock)
            self.assertEqual(files['acmp/ordinary/body-0.html'], (fixtures.ROOT / 'ordinary/body-0.html').read_bytes())


if __name__ == '__main__':
    unittest.main()
