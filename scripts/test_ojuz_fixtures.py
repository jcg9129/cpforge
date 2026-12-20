"""Offline checks for reproducibility, selection, sample bytes and fixture delivery."""
import io
from pathlib import Path
import tempfile
import tomllib
import unittest
from unittest.mock import patch
import zipfile

import ojuz_fixtures as fixtures
import site_fixtures

REPO = Path(__file__).resolve().parent.parent


def comparable(data):
    """Archives by entry (deflate output may differ between zlib builds); other files by bytes."""
    if data.startswith(b'PK\x03\x04'):
        try:
            with zipfile.ZipFile(io.BytesIO(data)) as z:
                return ('zip', tuple((i.filename, i.compress_type, z.read(i)) for i in z.infolist()))
        except zipfile.BadZipFile:
            pass
    return data


class OjuzFixtures(unittest.TestCase):
    def test_rebuild_is_byte_identical(self):
        with tempfile.TemporaryDirectory(prefix='.ojuz-fixtures-', dir=REPO) as temporary:
            root = Path(temporary)
            with patch.object(fixtures, 'ROOT', root):
                fixtures.main()
            actual = {p.relative_to(root): comparable(p.read_bytes()) for p in root.rglob('*') if p.is_file()}
        expected = {p.relative_to(fixtures.ROOT): comparable(p.read_bytes()) for p in fixtures.ROOT.rglob('*') if p.is_file()}
        self.assertEqual(actual, expected)

    def test_requests_and_zip_samples(self):
        cases = sorted(fixtures.ROOT.glob('*/case.toml'))
        self.assertGreaterEqual(len(cases), 50)
        sample_pairs = []
        for path in cases:
            with self.subTest(case=path.parent.name):
                doc = tomllib.loads(path.read_text())
                exchanges = doc.get('exchange', [])
                self.assertLessEqual(len(exchanges), 2)
                if path.parent.name.startswith('unsupported-'):
                    self.assertEqual(exchanges, [])
                    continue
                self.assertEqual(exchanges[0]['url'], fixtures.URL)
                if len(exchanges) == 2:
                    self.assertEqual(exchanges[1]['url'], fixtures.ASSET.replace('lamps.zip', 'lamps%20set.zip') if path.parent.name == 'encoded-name' else fixtures.ASSET)
                for exchange in exchanges:
                    self.assertTrue((path.parent / exchange['body']).is_file())
                expected = doc['expect']
                if 'attachment' in expected:
                    with zipfile.ZipFile(path.parent / expected['attachment']) as z:
                        names = z.namelist()
                        if 'grader_task' in expected['warnings']:
                            self.assertEqual(expected['samples'], [])
                        for pair in expected['samples']:
                            sample_pairs.append((pair['input'], pair['answer']))
                            self.assertTrue(pair['input'] == '' or pair['input'].endswith('\n'))
                            self.assertTrue(pair['answer'] == '' or pair['answer'].endswith('\n'))
                        if path.parent.name == 'plain-pairs':
                            self.assertEqual(z.read('examples/2.in'), b'2\r\n')
                            self.assertEqual([p['input'] for p in expected['samples']], ['2\n', '10\n'])
                            self.assertIn('examples/10.ans', names)
        self.assertEqual(len(sample_pairs), len(set(sample_pairs)))

    def test_builder_accepts_adapter_and_preserves_archive(self):
        with tempfile.TemporaryDirectory(prefix='.ojuz-bundle-', dir=REPO) as temporary:
            root = Path(temporary)
            case = root / 'ojuz/plain-pairs'
            case.mkdir(parents=True)
            for file in (fixtures.ROOT / 'plain-pairs').iterdir():
                (case / file.name).write_bytes(file.read_bytes())
            (case / 'provenance.toml').write_text('source_url = "https://example.invalid/synthetic"\n')
            data, lock = site_fixtures.build(root, '2026-12-20.0')
            files = site_fixtures.validate(data, lock)
            self.assertEqual(lock['cases'], 1)
            self.assertEqual(files['ojuz/plain-pairs/body-1.bin'], (case / 'body-1.bin').read_bytes())


if __name__ == '__main__':
    unittest.main()
