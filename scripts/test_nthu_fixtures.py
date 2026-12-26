"""Offline NTHUOJ fixture reproducibility, independent bytes and case maxima."""
from decimal import Decimal, InvalidOperation
from html import unescape
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

import nthu_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


def text(html):
    return ' '.join(unescape(re.sub(r'<[^>]+>', '', html)).split())


def samples(raw):
    # HTML input-stream normalization precedes entity decoding; references may
    # introduce CR again. An opening LF is removed once by tree construction.
    raw = raw.replace('\r\n', '\n').replace('\r', '\n')
    sides = []
    for side in ['In', 'Out']:
        matches = re.findall(r'<textarea id="1001_sample' + side + r'">(.*?)</textarea>', raw, re.S)
        if len(matches) != 1:
            raise ValueError('sample marker')
        value = unescape(matches[0]).removeprefix('\n')
        value = value.replace('\r\n', '\n').replace('\r', '\n').replace('\u00a0', ' ')
        sides.append(value + '\n' if value and not value.endswith('\n') else value)
    if not any(sides):
        return []
    if not all(sides):
        raise ValueError('pairing')
    return [tuple(sides)]


def maxima(raw):
    rows = re.findall(r'<tr>(.*?)</tr>', raw, re.S)
    values = [[], []]
    valid = [True, True]
    for row in rows:
        if '<th>' in row:
            continue
        cells = [text(c) for c in re.findall(r'<td>(.*?)</td>', row, re.S)]
        if len(cells) != 3 or not re.fullmatch(r'Case [0-9]+', cells[0]):
            return {}
        for column, (pattern, scale) in enumerate([(r'([0-9]+(?:\.[0-9]+)?) sec', 1000),
                                                   (r'([0-9]+) MB', 1 << 20)]):
            matched = re.fullmatch(pattern, cells[column + 1])
            if not matched:
                valid[column] = False
                continue
            try:
                number = Decimal(matched[1]) * scale
                if not 0 < number <= 1 << 53 or number != number.to_integral_value():
                    valid[column] = False
                else:
                    values[column].append(int(number))
            except InvalidOperation:
                valid[column] = False
    return {field: max(numbers) for field, numbers, good in zip(['time_ms', 'memory_bytes'], values, valid)
            if good and numbers}


class NthuFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_byte_identical(self):
        with TemporaryDirectory(prefix='.nthu-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_samples_titles_maxima_and_request_shapes(self):
        records = self.records()
        self.assertGreaterEqual(len(records), 50)
        for path in tree(fixtures.ROOT):
            site_fixtures.checked_path('nthu/' + path.as_posix())
        for name, record in records.items():
            with self.subTest(case=name):
                self.assertEqual(record['adapter'], 'nthu')
                expected = record['expect']
                exchanges = record.get('exchange', [])
                if 'failure' in expected:
                    before_http = expected['failure'] == 'unsupported' and expected['reason'] != 'kind'
                    self.assertEqual(len(exchanges), 0 if before_http else 1)
                    continue
                self.assertEqual(expected['identity'], 'nthu:1001')
                self.assertEqual(expected['url'], fixtures.URL)
                self.assertEqual(expected['kind'], 'batch')
                self.assertEqual(len(exchanges), 1)
                exchange = exchanges[0]
                self.assertEqual(exchange['url'], fixtures.URL)
                self.assertEqual(exchange['status'], 200)
                self.assertEqual(exchange['headers'], [['Content-Type', 'text/html; charset=utf-8']])
                raw = (fixtures.ROOT / name / exchange['body']).read_bytes().decode('utf-8')
                pairs = [(p['input'], p['answer']) for p in expected['samples']]
                self.assertEqual(len(pairs), len(set(pairs)))
                self.assertEqual(samples(raw), pairs)
                self.assertLessEqual(len(pairs), 1)
                self.assertEqual(maxima(raw), expected['limits'])
                title = text(re.search(r'<div class="pname"><h2>(.*?)</h2>', raw, re.S)[1])
                self.assertTrue(title.startswith('1001 -'))
                title = title[len('1001 -'):].strip()
                if title and len(title.encode('utf-8')) <= 1024:
                    self.assertEqual(expected['title'], title)
                else:
                    self.assertNotIn('title', expected)
                    self.assertIn('title_unparsed', expected['warnings'])
                for field in ['time_ms', 'memory_bytes']:
                    self.assertEqual(expected['availability'][field], field in expected['limits'])
                    self.assertEqual(f'limits_unparsed{{{field}}}' in expected['warnings'], field not in expected['limits'])
        self.assertEqual(records['limit-maxima']['expect']['limits'], {'time_ms': 2000, 'memory_bytes': 128 << 20})

    def test_partial_judge_precedes_missing_samples_and_empty_pairing(self):
        records = self.records()
        for side in ['code', 'header']:
            record = records['partial-judge-' + side]
            self.assertEqual(record['expect'], {'failure': 'unsupported', 'reason': 'kind'})
            raw = (fixtures.ROOT / ('partial-judge-' + side) / 'body-0.html').read_text(encoding='utf-8')
            self.assertIn('Partial Judge ' + side.title(), raw)
            with self.assertRaisesRegex(ValueError, 'sample marker'):
                samples(raw)
        self.assertEqual(records['empty-textareas']['expect']['samples'], [])
        self.assertEqual(records['empty-textareas']['expect']['warnings'], ['no_samples'])
        for name in ['one-empty-input', 'one-empty-output']:
            raw = (fixtures.ROOT / name / 'body-0.html').read_text(encoding='utf-8')
            with self.assertRaisesRegex(ValueError, 'pairing'):
                samples(raw)
            self.assertEqual(records[name]['expect'], {'failure': 'parser_failure', 'reason': 'pairing'})

    def test_private_builder_preserves_literal_crlf(self):
        with TemporaryDirectory(prefix='.nthu-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'nthu/canonical-bytes'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'canonical-bytes').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                "source_url='https://example.invalid/synthetic'\nretrieval_date='2026-12-26'\n"
                "stripped='invented fixture'\nreview_date='2026-12-26'\n", encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            body = files['nthu/canonical-bytes/body-0.html']
            self.assertIn(b'\r\n', body)
            self.assertEqual(body, (fixtures.ROOT / 'canonical-bytes/body-0.html').read_bytes())

    def test_transport_host_count_and_registries(self):
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        count, hosts = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S).groups()
        hosts = re.findall(r'"([^"]+)"', hosts)
        self.assertEqual(int(count), len(hosts))
        self.assertEqual(len(hosts), len(set(hosts)))
        self.assertIn('acm.cs.nthu.edu.tw', hosts)
        profile = (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8')
        for host in hosts:
            self.assertIn('DNS:' + host, profile)
        for path in ['src/names.rs', 'src/sites/fixtures.rs', 'src/sites/tests.rs', 'src/cli.rs',
                     'src/ui/format.rs', 'scripts/live_smoke.py', 'tests/cli_fetch/from_html.rs',
                     'docs/contracts/storage.md', 'book/src/sites-table.md']:
            self.assertIn('nthu', (REPO / path).read_text(encoding='utf-8'), path)


if __name__ == '__main__':
    unittest.main()
