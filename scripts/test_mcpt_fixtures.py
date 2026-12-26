"""Offline MCPT edge fixtures, reproducibility, registration and delivery."""
from pathlib import Path
import re
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch

import docs_sites
import live_smoke
import mcpt_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parents[1]


def tree(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob('*') if p.is_file()}


class McptFixtures(unittest.TestCase):
    def records(self):
        return {p.parent.name: tomllib.loads(p.read_text(encoding='utf-8'))
                for p in fixtures.ROOT.glob('*/case.toml')}

    def test_rebuild_is_identical(self):
        with TemporaryDirectory(prefix='.mcpt-', dir=REPO / 'tests') as temporary:
            with patch.object(fixtures, 'ROOT', Path(temporary)):
                fixtures.main()
            self.assertEqual(tree(Path(temporary)), tree(fixtures.ROOT))

    def test_only_error_and_identity_edge_cases(self):
        records = self.records()
        self.assertEqual(len(records), 24)
        for name, record in records.items():
            self.assertEqual(record['adapter'], 'mcpt')
            if name.startswith(('unsupported-', 'contest')):
                self.assertNotIn('exchange', record)
                self.assertEqual(record['expect'], dict(failure='unsupported', reason=(
                    'contest_no_parser' if name.startswith('contest') else 'url')))
            else:
                self.assertEqual(len(record['exchange']), 1)
                self.assertEqual(record['exchange'][0]['url'], fixtures.URL)
        self.assertEqual(records['not-found']['exchange'][0]['status'], 404)
        self.assertEqual(records['not-found']['expect']['failure'], 'not_found')
        self.assertEqual(records['login-redirect']['expect']['failure'], 'auth_required')
        for name in ['comments', 'empty-host-canonical']:
            record = records[name]
            page = (fixtures.ROOT / name / 'body-0.html').read_text(encoding='utf-8')
            self.assertIn('class="content content-description"', page)
            self.assertIn('This is an interactive problem.', page)
            self.assertEqual(record['expect']['kind'], 'batch')
            self.assertEqual(record['expect']['samples'], [{'input': '4 9\n', 'answer': '13\n'}])
        page = (fixtures.ROOT / 'empty-host-canonical/body-0.html').read_text(encoding='utf-8')
        self.assertEqual(page.count('https:///problem/sum1'), 2)

    def test_private_packaging_and_registries(self):
        with TemporaryDirectory(prefix='.mcpt-builder-', dir=REPO / 'tests') as temporary:
            source = Path(temporary) / 'source'
            target = source / 'mcpt/comments'
            target.mkdir(parents=True)
            for path in (fixtures.ROOT / 'comments').iterdir():
                (target / path.name).write_bytes(path.read_bytes())
            (target / 'provenance.toml').write_text(
                f"source_url='{fixtures.URL}'\nretrieval_date='2026-12-26'\n"
                "stripped='synthetic'\nreview_date='2026-12-26'\n", encoding='utf-8')
            archive, lock = site_fixtures.build(source, '2026-12-26.1')
            files = site_fixtures.validate(archive, lock)
            self.assertIn('mcpt/comments/body-0.html', files)
        self.assertIn('| `mcpt` | `' + fixtures.URL, docs_sites.table())
        self.assertFalse(any(problem.adapter == 'mcpt' for problem in live_smoke.PROBLEMS))
        hooks = (REPO / 'src/http/test_hooks.rs').read_text(encoding='utf-8')
        array = re.search(r'FIXTURE_HOSTS: \[&str; (\d+)\] = \[(.*?)\];', hooks, re.S)
        self.assertEqual(int(array[1]), len(re.findall(r'"[^"]+"', array[2])))
        self.assertIn('"mcpt.ca"', array[2])
        self.assertNotIn('"www.mcpt.ca"', array[2])
        self.assertIn('DNS:mcpt.ca,', (REPO / 'tests/http_tls_fixtures.py').read_text(encoding='utf-8'))
        self.assertIn('tests/fixtures/sites/mcpt/** -text', (REPO / '.gitattributes').read_text(encoding='utf-8'))


if __name__ == '__main__':
    unittest.main()
