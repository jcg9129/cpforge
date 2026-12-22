"""Offline regression tests. Byte streams below are fixed terminal recordings.

No subprocess, cpf binary, fixture bundle or network is used by these tests.
"""
import contextlib
import io
import json
from pathlib import Path
import re
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET

import pyte

import docs_images as images
import docs_links as links
import docs_sites as sites

NS = {'svg': 'http://www.w3.org/2000/svg'}


def screen(data, columns=100, lines=3):
    result = pyte.Screen(columns, lines)
    pyte.ByteStream(result).feed(data)
    return result


def normalised(text, **kwargs):
    value = screen(text.encode(), columns=180, lines=1)
    cells = [value.buffer[0][x] for x in range(value.columns)]
    return ''.join(cell.data for cell in images.normalise_cells(cells, **kwargs)).rstrip()


class RendererTests(unittest.TestCase):
    def svg(self, data, **kwargs):
        return ET.fromstring(images.render(screen(data), 'cpf test <demo> & "quotes"', **kwargs))

    def test_cursor_moves_carriage_return_and_erase(self):
        value = screen(b'old text\rnew\x1b[K\r\nsecond\x1b[2;1HSECOND')
        self.assertEqual(value.display[0].strip(), 'new')
        self.assertEqual(value.display[1].strip(), 'SECOND')

    def test_split_utf8_and_escape_sequences(self):
        value = pyte.Screen(20, 2)
        stream = pyte.ByteStream(value)
        for chunk in [b'\x1b[3', b'1m\xe2', b'\x9c\x93\x1b[0m']:
            stream.feed(chunk)
        self.assertEqual(value.buffer[0][0].data, '✓')
        self.assertEqual(value.buffer[0][0].fg, 'red')

    def test_all_sixteen_ansi_colours(self):
        for code in list(range(30, 38)) + list(range(90, 98)):
            with self.subTest(code=code):
                value = screen(f'\x1b[{code}mX'.encode())
                cell = value.buffer[0][0]
                self.assertIn(cell.fg, images.ANSI)
                svg = images.render(value, 'cpf test')
                self.assertIn(images.ANSI[cell.fg], svg)

    def test_256_and_truecolour_foreground_background(self):
        svg = self.svg(b'\x1b[38;5;196;48;5;22mX\x1b[38;2;1;2;3;48;2;4;5;6mY')
        self.assertEqual(svg.find(".//svg:text[@x='16'][@y='69']", NS).get('fill'), '#ff0000')
        self.assertEqual(svg.find(".//svg:text[@x='25'][@y='69']", NS).get('fill'), '#010203')
        self.assertIsNotNone(svg.find(".//svg:rect[@fill='#040506']", NS))

    def test_bold_underline_inverse_and_reset(self):
        svg = self.svg(b'\x1b[1;4;7;31;44mX\x1b[0mY')
        char = svg.find(".//svg:text[@x='16'][@y='69']", NS)
        self.assertEqual(char.get('font-weight'), 'bold')
        self.assertEqual(char.get('text-decoration'), 'underline')
        self.assertEqual(char.get('fill'), images.ANSI['blue'])
        self.assertIsNotNone(svg.find(".//svg:rect[@fill='#e06c75']", NS))
        reset = svg.find(".//svg:text[@x='25'][@y='69']", NS)
        self.assertIsNone(reset.get('font-weight'))
        self.assertEqual(reset.get('fill'), images.FG)

    def test_inverse_and_underline_spaces_are_drawn(self):
        svg = self.svg(b'\x1b[7m \x1b[0;4m ')
        self.assertIsNotNone(svg.find(".//svg:rect[@fill='#d8dee9']", NS))
        self.assertIsNotNone(svg.find(".//svg:text[@text-decoration='underline']", NS))

    def test_xml_escaping_and_self_contained_document(self):
        value = images.render(screen(b'<script>&"\''), '<title>&')
        svg = ET.fromstring(value)
        self.assertEqual(svg.find('svg:title', NS).text, '<title>&')
        self.assertIn('&lt;', value)
        self.assertNotIn('<script>', value)
        self.assertNotIn('href=', value)
        self.assertNotIn('@font-face', value)
        self.assertNotIn('<style', value)

    def test_unicode_wide_and_combining(self):
        svg = self.svg('界e\u0301'.encode())
        chars = [x.text for x in svg.findall('svg:g/svg:text', NS)][1:]
        self.assertIn('界', chars)
        self.assertIn('é', chars)
        self.assertEqual(chars.count('界'), 1)

    def test_wide_backgrounds_precede_the_glyph(self):
        svg = self.svg(b'\x1b[44m' + '界'.encode())
        elements = list(svg.find('svg:g', NS))
        glyph = next(index for index, element in enumerate(elements) if element.text == '界')
        backgrounds = [index for index, element in enumerate(elements) if element.tag.endswith('rect')]
        self.assertGreaterEqual(len(backgrounds), 2)
        self.assertTrue(all(index < glyph for index in backgrounds))

    def test_byte_identical_output(self):
        data = b'\x1b[2J\x1b[HOK small\r\n1/1 passed\r\n'
        self.assertEqual(images.render(screen(data), 'cpf test'), images.render(screen(data), 'cpf test'))

    def test_unknown_colour_fails_loudly(self):
        with self.assertRaises(ValueError):
            images.colour('invented', images.FG)

    def test_command_output_trims_only_bottom_rows_with_fixed_minimum(self):
        value = screen(b'first\r\n\r\nthird\r\nfourth\r\n', lines=22)
        svg = ET.fromstring(images.render(value, 'cpf test', trim=True))
        self.assertEqual(int(svg.get('height')), 4 * 19 + 2 * 16 + 38)
        # Preserve the interior empty row and the last line of output.
        self.assertIsNotNone(svg.find(".//svg:text[@y='126']", NS))
        for data in (b'', b'one line\r\n'):
            svg = ET.fromstring(images.render(screen(data, lines=22), 'cpf test', trim=True))
            self.assertEqual(int(svg.get('height')), images.MIN_OUTPUT_LINES * 19 + 2 * 16 + 38)

    def test_ui_keeps_the_declared_height(self):
        value = screen(b'Workspace', lines=32)
        svg = ET.fromstring(images.render(value, 'cpf ui', trim=False))
        self.assertEqual(int(svg.get('height')), 32 * 19 + 2 * 16 + 38)

    def test_trimming_keeps_visible_styled_spaces(self):
        for style in (b'\x1b[44m ', b'\x1b[7m ', b'\x1b[4m '):
            with self.subTest(style=style):
                value = screen(b'output\x1b[8;1H' + style, lines=22)
                svg = ET.fromstring(images.render(value, 'cpf test', trim=True))
                self.assertEqual(int(svg.get('height')), 8 * 19 + 2 * 16 + 38)


class SubstitutionTests(unittest.TestCase):
    def test_full_job_ids_and_contextual_suffixes(self):
        job = '20261222230000123-abcdef0123456789'
        self.assertEqual(normalised('job ' + job), 'job 20000101000000000-0000000000000000')
        self.assertEqual(normalised('job abcdef'), 'job 000000')
        self.assertEqual(normalised('abcdef -> 123abc'), '000000 -> 000000')
        self.assertEqual(normalised('token abcdef; answer 123abc'), 'token abcdef; answer 123abc')

    def test_failure_epoch_preserves_sequence_iteration_and_shrunk_suffix(self):
        self.assertEqual(normalised('saved f-' + 'ab' * 16 + '-12-7-s'), 'saved f-' + '0' * 32 + '-12-7-s')

    def test_job_mapping_keeps_history_entries_distinct(self):
        first = '20261222230000123-abcdef0123456789'
        second = '20261222230000124-abcdef0123456780'
        mapping = [(first, '20000101000000000-0000000000000001'),
                   (second, '20000101000000000-0000000000000002')]
        self.assertEqual(normalised('job 456789', job_ids=mapping), 'job 000001')
        self.assertEqual(normalised('456789 -> 456780', job_ids=mapping), '000001 -> 000002')
        self.assertEqual(normalised(first + ' ' + second, job_ids=mapping), mapping[0][1] + ' ' + mapping[1][1])

    def test_timestamp_forms(self):
        for stamp in ('2026-12-22T23:12:45.123Z', '2026-12-22T23:12:45Z', '2026-12-22 23:12:45+00:00'):
            with self.subTest(stamp=stamp):
                self.assertEqual(normalised(stamp), '2000-01-01T00:00:00Z')
        self.assertEqual(normalised('12-22 23:12:45'), '01-01 00:00:00')

    def test_only_the_known_temp_prefix_is_replaced(self):
        self.assertEqual(normalised('/work/tmp-123/home/notes /other/file', replacements=[('/work/tmp-123', '/demo')]), '/demo/home/notes /other/file')
        self.assertEqual(normalised('/home/someone/answer'), '/home/someone/answer')

    def test_measurements_preserve_limits_and_exit_status(self):
        expected = 'time TIME / 10 s | memory MEM / 512 MiB | exit 0'
        for text in ('time 0.831 ms / 10 s | memory 14.2 MiB / 512 MiB | exit 0',
                     'time 130 ms / 10 s | memory 512.1 MiB / 512 MiB | exit 0'):
            self.assertEqual(normalised(text), expected)

    def test_test_table_fixed_width_time_field(self):
        self.assertEqual(normalised('| OK      12 ms #------- small |'), normalised('| OK       3 ms #------- small |'))

    def test_transcript_relative_time(self):
        self.assertEqual(normalised(' +    12984us read 2 B @0 3'), ' +     TIMEus read 2 B @0 3')
        self.assertEqual(normalised('gap 19 ms'), 'gap TIME')

    def test_problem_data_seed_commands_and_error_numbers_survive(self):
        for text in ('3', '1 2', 'seed 42', 'cpf test --deadline 2s',
                     'input: 12 ms 512 MiB', 'print("10 s")', 'error 123', 'TLE wall deadline 2s'):
            self.assertEqual(normalised(text), text)

    def test_metrics_can_be_disabled_for_source_and_data_captures(self):
        text = 'time 12 ms / 10 s | memory 14 MiB'
        self.assertEqual(normalised(text, metrics=False), text)

    def test_live_gauge_label_and_spinner_are_deterministic(self):
        self.assertEqual(normalised('--------------------------------------- 0 / 1 tests | 35 ms'),
                         normalised('-------------------------------------- 0 / 1 tests | 135 ms'))
        self.assertEqual(normalised('|  /  12 ms #------- small / 10 s |'),
                         normalised('|  -  130 ms #------- small / 10 s |'))

    def test_svg_bytes_match_when_only_measurements_change(self):
        first = b'\x1b[38;2;10;20;30m| time 0.831 ms / 10 s | memory 14.2 MiB | exit 0'
        second = b'\x1b[38;2;10;20;30m| time 130 ms / 10 s | memory 145.2 MiB | exit 0'
        self.assertEqual(images.render(screen(first), 'cpf ui'), images.render(screen(second), 'cpf ui'))


class LinkCheckerTests(unittest.TestCase):
    def test_files_base_paths_fragments_encoding_and_external_links(self):
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            (root / 'index.html').write_text('<a href="/cpforge/next.html#one%20two">next</a><a href="https://example.invalid/missing">external</a><img src="image.svg">')
            (root / 'next.html').write_text('<h1 id="one two">Title</h1><a href="index.html">back</a>')
            (root / 'image.svg').write_text('<svg/>')
            self.assertEqual(links.check(root), [])

    def test_missing_image_missing_fragment_and_escape_fail(self):
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            (root / 'index.html').write_text('<a href="#absent">a</a><img src="missing.svg"><a href="../escape.html">out</a><a href="/other/">base</a>')
            errors = links.check(root)
            self.assertEqual(len(errors), 4)
            self.assertTrue(any('missing fragment' in error for error in errors))
            self.assertTrue(any('missing.svg' in error for error in errors))


class BookTests(unittest.TestCase):
    def test_every_declared_capture_is_used_and_every_image_is_declared(self):
        ids = {item['id'] for item in images.captures()}
        refs = set()
        for chapter in (images.ROOT / 'book/src').glob('*.md'):
            refs.update(re.findall(r'images/generated/([a-z0-9-]+)\.svg', chapter.read_text()))
        self.assertEqual(ids, refs)

    def test_all_capture_recipes_exist_and_ui_waits_are_bounded(self):
        recipes = {'empty', 'init', 'saved-html', 'quick-bad', 'quick-good', 'local', 'checker',
                   'interactive', 'stress', 'ui', 'ui-live', 'ui-stress', 'ui-transcript'}
        for item in images.captures():
            self.assertIn(item['setup'], recipes)
            self.assertGreaterEqual(item['columns'], 80)
            self.assertLessEqual(item['columns'], 100)
            if item.get('steps'):
                self.assertEqual(item['columns'], 100)
            for step in item.get('steps', []):
                self.assertTrue(step['wait'])
                self.assertLessEqual(step.get('timeout', 30), 60)

    def test_fetch_commands_show_the_normal_path_and_saved_html_is_separate(self):
        items = {item['id']: item for item in images.captures()}
        self.assertEqual(items['fetch']['command'], 'cpf fetch https://cses.fi/problemset/task/1')
        self.assertEqual(items['fetch']['replay'], 'problem')
        self.assertEqual(items['fetch-contest']['command'], 'cpf fetch https://cses.fi/510/list/ --only A')
        self.assertEqual(items['fetch-contest']['replay'], 'contest')
        for item in items.values():
            self.assertNotIn('CPF_HTTP', item['command'])
            self.assertEqual(item.get('title', item['command']), item['command'])
            if '--from-html' in item['command']:
                self.assertEqual(item['id'], 'fetch-from-html')
                self.assertEqual(item['setup'], 'saved-html')

    def test_replays_use_fixture_wire_bytes_and_contest_selection(self):
        expected_urls = {
            'problem': ['https://cses.fi/problemset/task/1'],
            'contest': ['https://cses.fi/510/list/', 'https://cses.fi/510/task/A'],
        }
        for kind, urls in expected_urls.items():
            with self.subTest(kind=kind):
                # Exercise the JSON boundary used by CPF_HTTP_REPLAY.
                exchanges = json.loads(json.dumps(images.replay_exchanges(kind)))
                self.assertEqual([e['url'] for e in exchanges], urls)
                for relative, wire in zip(images.REPLAY_CASES[kind], exchanges, strict=True):
                    directory, case = images.fixture_case(relative)
                    exchange = case['exchange'][0]
                    self.assertEqual(wire['status'], 200)
                    self.assertFalse(wire['conditional'])
                    self.assertEqual(wire['headers'], exchange['headers'])
                    self.assertEqual(bytes(wire['body_bytes']), (directory / exchange['body']).read_bytes())
                    self.assertNotIn('body_encoding', wire)
                    self.assertNotIn('body', wire)
        _, contest = images.fixture_case('cses/contest-list')
        _, problem = images.fixture_case('cses/contest-task')
        self.assertIn(['A', problem['expect']['identity']], contest['expect']['members'])

    def test_local_setup_uses_cli_language_without_replacing_init_config(self):
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)

            def init_config(cpf, env, cwd, *args, **kwargs):
                if args == ('init',):
                    images.write(cwd, 'cpforge.toml', 'schema = 1\n')

            with patch.object(images, 'run', side_effect=init_config) as run:
                work = images.setup('local', root, Path('cpf'), {})
            self.assertEqual((work / 'cpforge.toml').read_text(), 'schema = 1\n')
            self.assertIn(('add', 'sum', '--language', 'python'), [c.args[3:] for c in run.call_args_list])
            self.assertFalse((work / 'saved.html').exists())

    def test_quick_start_preserves_workspace_and_fetched_metadata(self):
        chapter = (images.ROOT / 'book/src/quick-start.md').read_text()
        self.assertEqual(re.findall(r'```cpp\n(.*?)```', chapter, re.DOTALL),
                         [images.CPP_BAD, images.CPP_GOOD])
        for recipe, source in [('quick-bad', images.CPP_BAD), ('quick-good', images.CPP_GOOD)]:
            with self.subTest(recipe=recipe), tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
                root = Path(temp)
                metadata = 'schema = 1\n[problem]\nid = "cses:1"\ntitle = "New Problem"\n'

                def create_records(cpf, env, cwd, *args, **kwargs):
                    if args == ('init',):
                        images.write(cwd, 'cpforge.toml', 'schema = 1\n')
                    elif args == ('fetch', 'https://cses.fi/problemset/task/1'):
                        images.write(cwd, 'problems/cses/1/problem.toml', metadata)

                env = {'XDG_CONFIG_HOME': str(root / 'config')}
                with patch.object(images, 'run', side_effect=create_records) as run:
                    work = images.setup(recipe, root, Path('cpf'), env)
                self.assertEqual((work / 'cpforge.toml').read_text(), 'schema = 1\n')
                # The guide's one-time user setting, not a per-problem edit.
                self.assertEqual((root / 'config/cpforge/config.toml').read_text(),
                                 'schema = 1\ndefault_language = "cpp"\n')
                self.assertEqual((work / 'problems/cses/1/problem.toml').read_text(), metadata)
                problem = work / 'problems/cses/1'
                self.assertTrue((problem / 'problem.toml').read_text().startswith(metadata))
                self.assertEqual((problem / 'main.cpp').read_text(), source)
                self.assertFalse((problem / 'main.py').exists())
                self.assertFalse((work / 'saved.html').exists())
                self.assertEqual([c.args[3:] for c in run.call_args_list], [
                    ('init',), ('fetch', 'https://cses.fi/problemset/task/1'), ('switch', 'cses:1')])

    def test_generated_site_table_is_current_and_covers_adapters(self):
        self.assertEqual(sites.TARGET.read_text(), sites.table())
        adapters = {p.stem for p in (images.ROOT / 'src/sites').glob('*.rs') if (images.ROOT / 'tests/fixtures/sites' / p.stem).is_dir()}
        table = sites.table()
        for adapter in adapters:
            self.assertIn(f'| `{adapter}` |', table)

    def test_unknown_capture_is_a_usage_error_before_execution(self):
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as error:
            images.main(['--cpf', __file__, '--only', 'does-not-exist'])
        self.assertEqual(error.exception.code, 2)


if __name__ == '__main__':
    unittest.main()
