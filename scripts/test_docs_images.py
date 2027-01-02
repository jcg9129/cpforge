"""Offline regression tests. Byte streams below are fixed terminal recordings.

No subprocess, cpf binary, fixture bundle or network is used by these tests.
"""
import contextlib
import io
import json
from pathlib import Path
import re
import tempfile
import tomllib
import unittest
from unittest.mock import Mock, patch
import xml.etree.ElementTree as ET

import docs_images as images
import docs_links as links
import docs_sites as sites

NS = {'svg': 'http://www.w3.org/2000/svg'}


def screen(data, columns=100, lines=3):
    import pyte

    result = pyte.Screen(columns, lines)
    pyte.ByteStream(result).feed(data)
    return result


def normalised(text, **kwargs):
    value = screen(text.encode(), columns=180, lines=1)
    cells = [value.buffer[0][x] for x in range(value.columns)]
    images._OFFSET_STEP[0] = 0  # as render() does for each screen
    return ''.join(cell.data for cell in images.normalise_cells(cells, **kwargs)).rstrip()


class RendererTests(unittest.TestCase):
    def test_command_temp_paths_are_normalized_before_wrapping(self):
        rendered = []
        for root in ("/tmp/cpf-docs-short", "/tmp/long-capture-directory/cpf-docs-random123"):
            raw = f"\x1b[33mwarning: {root}/home/config.toml:7:1\x1b[0m sample 123\r\nnext line".encode()
            value = images.command_screen(raw, 45, 5, Path(root))
            svg = images.render(value, 'cpf config', trim=True)
            rendered.append(svg)
            text = ''.join(images.screen_text(svg))
            self.assertIn('/tmp/cpf-demo/home/config.toml:7:1', text)
            self.assertIn('sample 123', text)
            self.assertIn('next line', text)
            self.assertNotIn(root, text)
        self.assertEqual(*rendered)

    def test_live_finished_run_time_is_fixed_and_keeps_width(self):
        for measured in ('783 ms', '696 ms'):
            line = f'│ ✓   {measured}  [build]  exit 0 | awaiting decision | build  │'
            self.assertEqual(normalised(line), '│ ✓    12 ms  [build]  exit 0 | awaiting decision | build  │')

    def test_live_run_time_and_gauge_do_not_depend_on_measured_widths(self):
        rows = set()
        for measured in ('96 ms', '783 ms', '1.25 s'):
            # The UI right-aligns the time in a fixed field before the border.
            rows.add(normalised(f'│ ✓ {measured:>8}  [build]  exit 0 | awaiting decision | build  │'))
        self.assertEqual(len(rows), 1, rows)
        gauges = set()
        for gauge, elapsed in (('▰' * 39 + '▱' * 40, '98 ms'), ('▰' * 39 + '▱' * 39, '1.25 s')):
            gauges.add(normalised(f'{gauge}  1 / 2 tests | {elapsed}'))
        self.assertEqual(len(gauges), 1, gauges)

    def test_transcript_offsets_increase_down_a_screen(self):
        images._OFFSET_STEP[0] = 0
        rows = []
        for line in (' +    12984us read 2 B @0 3', ' +       77us sent 2 B @0 3'):
            value = screen(line.encode(), columns=180, lines=1)
            cells = [value.buffer[0][x] for x in range(value.columns)]
            rows.append(''.join(c.data for c in images.normalise_cells(cells)).rstrip())
        self.assertEqual(rows, [' +      431us read 2 B @0 3', ' +      568us sent 2 B @0 3'])

    def svg(self, data, **kwargs):
        return ET.fromstring(images.render(screen(data), 'cpf test <demo> & "quotes"', **kwargs))

    def test_cursor_moves_carriage_return_and_erase(self):
        value = screen(b'old text\rnew\x1b[K\r\nsecond\x1b[2;1HSECOND')
        self.assertEqual(value.display[0].strip(), 'new')
        self.assertEqual(value.display[1].strip(), 'SECOND')

    def test_split_utf8_and_escape_sequences(self):
        import pyte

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

    def test_light_terminal_uses_its_own_background_and_palette(self):
        svg = self.svg(b'\x1b[31mX\x1b[0mY', terminal='light')
        self.assertIsNotNone(svg.find(f".//svg:rect[@fill='{images.LIGHT_BG}']", NS))
        self.assertEqual(svg.find(".//svg:text[@x='16'][@y='69']", NS).get('fill'), images.LIGHT_ANSI['red'])
        self.assertEqual(svg.find(".//svg:text[@x='25'][@y='69']", NS).get('fill'), images.LIGHT_FG)
        svg = self.svg(b'\x1b[38;5;2mX\x1b[38;2;1;2;3mY', terminal='light')
        self.assertEqual(svg.find(".//svg:text[@x='16'][@y='69']", NS).get('fill'), images.LIGHT_ANSI['green'])
        self.assertEqual(svg.find(".//svg:text[@x='25'][@y='69']", NS).get('fill'), '#010203')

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
        glyph = svg.find(".//svg:text[@x='16'][@y='69']", NS)
        self.assertEqual(glyph.get('textLength'), '18')

    def test_unicode_borders_and_blocks_have_exact_cell_widths(self):
        svg = self.svg('┌─┬─┐\r\n│▰▱█│\r\n└─┴─┘'.encode())
        for y in (69, 88, 107):
            cells = svg.findall(f".//svg:text[@y='{y}']", NS)
            self.assertEqual([int(cell.get('x')) for cell in cells], [16, 25, 34, 43, 52])
            for cell in cells:
                self.assertEqual(cell.get('textLength'), '9')
                self.assertEqual(cell.get('lengthAdjust'), 'spacingAndGlyphs')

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
        self.assertEqual(normalised('job ' + job), 'job 20261222120000000-6b1a9c3e4d8fa2c1')
        self.assertEqual(normalised('submission v-20261223T144117762Z-e93e98de (stage, tested)'),
                         'submission v-20261223T120000000Z-1a2b3c4d (stage, tested)')
        self.assertEqual(normalised('job abcdef'), 'job 8fa2c1')
        self.assertEqual(normalised('abcdef -> 123abc'), '8fa2c1 -> 8fa2c2')
        self.assertEqual(normalised('token abcdef; answer 123abc'), 'token abcdef; answer 123abc')

    def test_failure_epoch_preserves_sequence_iteration_and_shrunk_suffix(self):
        self.assertEqual(normalised('saved f-' + 'ab' * 16 + '-12-7-s'), 'saved f-7a3c9e21b8644f0da6e5128c93bf7402-12-7-s')
        # The 100-column stress list clips the id after its sequence number.
        self.assertEqual(normalised('│> f-' + 'ab' * 16 + '-0│'),
                         '│> f-7a3c9e21b8644f0da6e5128c93bf7402-0│')

    def test_job_mapping_keeps_history_entries_distinct(self):
        first = '20261222230000123-abcdef0123456789'
        second = '20261222230000124-abcdef0123456780'
        mapping = [(first, '20261222120000000-6b1a9c3e4d8fa2c1'),
                   (second, '20261222120000000-6b1a9c3e4e8fa2c2')]
        self.assertEqual(normalised('job 456789', job_ids=mapping), 'job 8fa2c1')
        self.assertEqual(normalised('456789 -> 456780', job_ids=mapping), '8fa2c1 -> 8fa2c2')
        self.assertEqual(normalised(first + ' ' + second, job_ids=mapping), mapping[0][1] + ' ' + mapping[1][1])
        self.assertEqual(normalised('local:sum | test | 12-22 23:12:45 | OK | 1 tests | 456789', job_ids=mapping),
                         'local:sum | test | 12-22 12:00:00 | OK | 1 tests | 8fa2c1')
        for width in (24, 30, 31, 34):
            for original, fixed in mapping:
                self.assertEqual(normalised(f'{original[:width]} 12-22 23:12:45 test', job_ids=mapping),
                                 f'{fixed[:width]} 12-22 12:00:00 test')
            if width >= 30:
                self.assertNotEqual(images.fixed_job(1)[:width], images.fixed_job(2)[:width])
        self.assertEqual(images.fixed_job(1), mapping[0][1])
        self.assertEqual(images.fixed_job(2), mapping[1][1])

    def test_timestamp_forms(self):
        for stamp in ('2026-12-22T23:12:45.123Z', '2026-12-22T23:12:45Z', '2026-12-22 23:12:45+00:00'):
            with self.subTest(stamp=stamp):
                self.assertEqual(normalised(stamp), '2026-12-22T12:00:00Z')
        self.assertEqual(normalised('12-22 23:12:45'), '12-22 12:00:00')
        self.assertEqual(normalised('2027-01-01 03:12 UTC'), '2026-12-22 12:00 UTC')

    def test_tab_aligned_timestamps_across_terminal_wraps(self):
        for columns in (100, 110):
            rendered = []
            for fraction in ('123', '123456', '123456789'):
                stamp = f'2026-12-22T23:12:45.{fraction}Z'
                raw = f'.: tags: [practice]\r\n.: workflow: in-progress\r\nlocal:sum\tin-progress\tpractice\t\t{stamp}\t{stamp}\t\t\t\r\n'
                rendered.append(images.render(screen(raw.encode(), columns=columns, lines=6), 'cpf ls', trim=True))
            self.assertEqual(rendered[0], rendered[1])
            self.assertEqual(rendered[1], rendered[2])
            text = images.screen_text(rendered[0])
            self.assertEqual(text[2].index('2026'), 56)
            self.assertIn('2026-12-22T12:00:00Z', ''.join(line.ljust(columns) for line in text))
            self.assertNotIn('23:12:45', ''.join(text))

    def test_compact_dates_stay_stable_when_the_listing_wraps(self):
        screens = []
        for stamp in ('2027-01-01 03:12 UTC', '2027-02-02 18:45 UTC'):
            raw = f'local:sum\tnew\t-\t-\t{stamp}\t{stamp}\t-\t-\t-\r\n'
            screens.append(images.render(screen(raw.encode(), columns=45, lines=5), 'cpf ls', trim=True))
        self.assertEqual(screens[0], screens[1])
        text = ''.join(images.screen_text(screens[0]))
        self.assertNotIn('2027-', text)

    def test_only_the_known_temp_prefix_is_replaced(self):
        self.assertEqual(normalised('/tmp/cpf-docs-a1b2c3d4/home/notes /other/file', replacements=[('/tmp/cpf-docs-a1b2c3d4', '/tmp/cpf-demo')]), '/tmp/cpf-demo/home/notes /other/file')
        self.assertEqual(normalised('/home/someone/answer'), '/home/someone/answer')

    def test_judge_detail_measurements_preserve_labelled_deadlines(self):
        for label in ('local stop 10 s', 'judge limit 1 s'):
            expected = f'time 12 ms ({label}) | memory 14.0 MiB (judge 256 MiB)'
            for text in (f'time 2 ms ({label}) | memory 3.1 MiB (judge 256 MiB)',
                         f'time 82 ms ({label}) | memory 9.4 MiB (judge 256 MiB)'):
                self.assertEqual(normalised(text), expected)

    def test_measurements_preserve_limits_and_exit_status(self):
        expected = 'time 12 ms / 10 s | memory 14.0 MiB / 512 MiB | exit 0'
        for text in ('time 0.831 ms / 10 s | memory 14.2 MiB / 512 MiB | exit 0',
                     'time 130 ms / 10 s | memory 512.1 MiB / 512 MiB | exit 0'):
            self.assertEqual(normalised(text), expected)

    def test_test_table_fixed_width_time_field(self):
        self.assertEqual(normalised('| OK      12 ms #------- small |'), normalised('| OK       3 ms #------- small |'))
        first = '│ OK    0.1 ms ▰▱▱▱▱▱▱▱ small'.ljust(40) + '│ time 3 ms / 10 s'.ljust(40) + '│'
        second = '│ OK     83 ms ▰▰▱▱▱▱▱▱ small'.ljust(40) + '│ time 831 ms / 10 s'.ljust(40) + '│'
        expected = normalised(first)
        self.assertEqual(expected, normalised(second))
        self.assertEqual([i for i, c in enumerate(expected) if c == '│'], [0, 40, 80])
        self.assertEqual(expected.index('small'), first.index('small'))
        self.assertIn('  12 ms ▰▱▱▱▱▱▱▱', expected)

    def test_transcript_relative_time(self):
        self.assertEqual(normalised(' +    12984us read 2 B @0 3'), ' +      431us read 2 B @0 3')
        self.assertEqual(normalised('gap 19 ms'), 'gap 1 ms')
        self.assertEqual(normalised('2 chunks | 0.4 s'), '2 chunks | 12 ms')
        self.assertEqual(normalised('wrong answer | S exit 0 | I exit 1 | 0.127 s'),
                         'wrong answer | S exit 0 | I exit 1 | 12 ms')
        self.assertEqual(normalised(' +        9us   read 2 B @0 3'),
                         ' +      431us   read 2 B @0 3')

    def test_compact_cli_measurements_and_clean_stress(self):
        self.assertEqual(
            normalised('sample-1  WA   0.84 s  4.7 MiB  line 1, token 1: expected 3, got -1'),
            'sample-1  WA   12 ms  3.1 MiB  line 1, token 1: expected 3, got -1')
        self.assertEqual(
            normalised('no failure in 500 iterations (seeds 1–500, 4.67 s)'),
            'no failure in 500 iterations (seeds 1–500, 3.20 s)')
        self.assertEqual(
            normalised(' +      <1 ms   read 0.002 KiB @0 3'),
            ' +       1 ms   read 0.002 KiB @0 3')

    def test_stress_cli_timings_and_artifact_bytes(self):
        self.assertEqual(normalised('1 iterations from seed 1 in 0.113s'),
                         '1 iterations from seed 1 in 0.125s')
        for role in ('generator', 'brute', 'candidate'):
            for wall in ('12127/12127/12127', '935/12588/13523'):
                self.assertEqual(normalised(f'{role}: 1 runs, wall min/max/total {wall} us'),
                                 f'{role}: 1 runs, wall min/max/total 12000/12000/12000 us')
        self.assertEqual(normalised('failures: 1 saved, 1 promoted, 0 not saved, 182 binaries bytes'),
                         'failures: 1 saved, 1 promoted, 0 not saved, 768 binaries bytes')
        self.assertEqual(normalised('build cache size: 18324 bytes'), 'build cache size: 32768 bytes')

    def test_relative_age_and_history_duration(self):
        for age in ('just now', '2 min ago', '11 h ago', '13 d ago'):
            self.assertEqual(normalised(f'last run  OK   | {age}'), 'last run  OK   | 2 min ago')
        for duration in ('0.431 ms', '431us', '1.23 s', '2m 01s'):
            self.assertEqual(normalised(f'1/1   {duration}'), '1/1   12 ms')

    def test_problem_data_seed_commands_and_error_numbers_survive(self):
        for text in ('3', '1 2', 'seed 42', 'cpf test --deadline 2s',
                     'input: 12 ms 512 MiB', 'print("10 s")', 'error 123', 'TLE wall deadline 2s'):
            self.assertEqual(normalised(text), text)
        for text in ('read 2 B @0 3', 'S -> I 2 bytes | I -> S 2 bytes',
                     'shrink: 8/5 -> 1/4, 3 attempts (complete)', 'input: just now',
                     'error: finished in 0.113s', '182 bytes', 'wall deadline 2s',
                     'input: 12 ms ##------', 'build cache cap: 1073741824 bytes'):
            self.assertEqual(normalised(text), text)

    def test_metrics_can_be_disabled_for_source_and_data_captures(self):
        text = 'time 12 ms / 10 s | memory 14 MiB'
        self.assertEqual(normalised(text, metrics=False), text)

    def test_live_gauge_label_and_spinner_are_deterministic(self):
        self.assertEqual(normalised('--------------------------------------- 0 / 1 tests | 35 ms'),
                         normalised('-------------------------------------- 0 / 1 tests | 135 ms'))
        self.assertEqual(normalised('|  /  12 ms #------- small / 10 s |'),
                         normalised('|  -  130 ms #------- small / 10 s |'))
        self.assertEqual(normalised('▱' * 50 + '  0 / 1 tests | 3 ms'),
                         normalised('▱' * 48 + '  0 / 1 tests | 123 ms'))
        self.assertEqual(normalised('│  ⠋  12 ms ▰▱▱▱▱▱▱▱ small / 10 s'.ljust(50) + '│'),
                         normalised('│  ⠏  1200 ms ▰▰▱▱▱▱▱▱ small / 10 s'.ljust(50) + '│'))

    def test_svg_bytes_match_when_only_measurements_change(self):
        first = b'\x1b[38;2;10;20;30m| time 0.831 ms / 10 s | memory 14.2 MiB | exit 0'
        second = b'\x1b[38;2;10;20;30m| time 130 ms / 10 s | memory 145.2 MiB | exit 0'
        self.assertEqual(images.render(screen(first), 'cpf ui'), images.render(screen(second), 'cpf ui'))


class DeterminismTests(unittest.TestCase):
    def test_two_generations_for_all_ids_then_committed_check(self):
        items = images.captures()
        self.assertEqual(len(items), 64)
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            committed = Path(temp)
            calls = []
            svg = images.render(screen(b'OK small'), 'cpf test')
            for item in items:
                (committed / f"{item['id']}.svg").write_text(svg)

            def generate(item, cpf, destination):
                calls.append((item['id'], destination.parent))
                destination.write_text(svg)

            with patch.object(images, 'generate', side_effect=generate), patch.object(images, 'OUTPUT', committed), contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(images.main(['--cpf', __file__, '--check-determinism', '--check']), 0)
            self.assertEqual([id_ for id_, _ in calls], [item['id'] for item in items] * 2)
            directories = {directory for _, directory in calls}
            self.assertEqual(len(directories), 2)
            self.assertNotIn(committed, directories)
            self.assertTrue(all(not directory.exists() for directory in directories))

    def test_equal_generations_still_fail_missing_committed_image_and_save_artifact(self):
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            committed, artifact = root / 'committed', root / 'artifact'
            svg = images.render(screen(b'OK small'), 'cpf test')

            def generate(item, cpf, destination):
                destination.write_text(svg)

            with patch.object(images, 'generate', side_effect=generate), patch.object(images, 'OUTPUT', committed), patch.dict(images.os.environ, {'CPF_DOCS_ARTIFACT_DIR': str(artifact)}), contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as errors:
                self.assertEqual(images.main(['--cpf', __file__, '--only', 'stress', '--check-determinism', '--check']), 1)
            self.assertIn('stale or missing SVGs: stress', errors.getvalue())
            self.assertNotIn('non-deterministic', errors.getvalue())
            self.assertEqual((artifact / 'stress.svg').read_text(), svg)
            self.assertFalse(committed.exists())

    def test_missed_value_fails_with_screen_diff_before_committed_check(self):
        calls = []

        def generate(item, cpf, destination):
            calls.append(destination.parent)
            # An unrecognised metric must stay visible and fail determinism.
            destination.write_text(images.render(screen(f'unknown timing: {len(calls)} ms'.encode()), 'cpf test'))

        errors = io.StringIO()
        with patch.object(images, 'generate', side_effect=generate), contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(errors):
            self.assertEqual(images.main(['--cpf', __file__, '--only', 'stress', '--check-determinism', '--check']), 1)
        self.assertIn('non-deterministic SVGs: stress', errors.getvalue())
        self.assertIn('-unknown timing: 1 ms', errors.getvalue())
        self.assertIn('+unknown timing: 2 ms', errors.getvalue())
        self.assertNotIn('stale or missing', errors.getvalue())
        self.assertTrue(all(not directory.exists() for directory in calls))

    def test_generation_failure_still_runs_second_pass_and_cleans_up(self):
        calls = []

        def generate(item, cpf, destination):
            calls.append(destination.parent)
            if len(calls) == 1:
                raise RuntimeError('capture failed')
            destination.write_text(images.render(screen(b'OK'), 'cpf test'))

        errors = io.StringIO()
        with patch.object(images, 'generate', side_effect=generate), contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(errors):
            self.assertEqual(images.main(['--cpf', __file__, '--only', 'stress', '--check-determinism']), 1)
        self.assertEqual(len(calls), 2)
        self.assertIn('capture failed', errors.getvalue())
        self.assertIn('capture missing from one generation', errors.getvalue())
        self.assertTrue(all(not directory.exists() for directory in calls))

    def test_byte_comparison_catches_style_only_changes(self):
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            first, second = Path(temp) / 'first', Path(temp) / 'second'
            first.mkdir()
            second.mkdir()
            (first / 'sample.svg').write_text(images.render(screen(b'OK'), 'cpf test'))
            (second / 'sample.svg').write_text(images.render(screen(b'\x1b[31mOK'), 'cpf test'))
            with contextlib.redirect_stderr(io.StringIO()) as errors:
                self.assertEqual(images.compare_captures(first, second, ['sample']), ['sample'])
            self.assertIn('screen text is identical', errors.getvalue())

    def test_screen_text_preserves_interior_spaces_and_empty_rows(self):
        svg = images.render(screen('界  e\u0301\r\n\r\nthird'.encode()), 'cpf test')
        self.assertEqual(images.screen_text(svg), ['界  é', '', 'third'])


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
        recipes = {'debug', 'active-link', 'submit', 'sites', 'selection', 'empty', 'init', 'saved-html', 'quick-bad', 'quick-good', 'local', 'checker',
                   'interactive', 'interactive-good', 'interactive-register', 'stress',
                   'interactive-adaptive-good', 'interactive-adaptive-bad',
                   'stress-samples', 'stress-config', 'stress-details', 'stress-promote',
                   'stress-fixed', 'stress-clean', 'ui', 'ui-light', 'ui-live', 'ui-stress', 'ui-transcript', 'ui-work-tabs', 'ui-tags', 'ui-palette', 'ui-archive-confirm'}
        for item in images.captures():
            self.assertIn(item['setup'], recipes)
            self.assertGreaterEqual(item['columns'], 80)
            self.assertLessEqual(item['columns'], 120)
            if item.get('steps'):
                self.assertEqual(item['columns'], 100)
                self.assertIn(item['command'], ('cpf ui', 'cpf --config light-user.toml ui', 'cpf switch', 'cpf contests atcoder'))
            for step in item.get('steps', []):
                self.assertTrue(step['wait'])
                self.assertLessEqual(step.get('timeout', 30), 60)

    def test_adaptive_captures_need_no_seed_and_show_the_failure_transcript(self):
        items = {item['id']: item for item in images.captures()}
        for id_ in ('interactive-adaptive-config', 'interactive-adaptive-good',
                    'interactive-adaptive-bad', 'ui-transcript'):
            self.assertNotIn('seed', items[id_])
        for id_ in ('interactive-adaptive-good', 'interactive-adaptive-bad'):
            self.assertEqual(items[id_]['command'], 'cpf test --case adaptive')
        self.assertEqual(items['interactive-adaptive-bad']['exit'], 1)
        self.assertEqual(items['interactive-adaptive-good'].get('exit', 0), 0)
        self.assertEqual(items['ui-transcript']['setup'], 'ui-transcript')
        self.assertEqual(items['ui-transcript']['steps'][-1]['keys'], 'I')

    def test_adaptive_generation_uses_the_regular_capture_environment(self):
        item = next(item for item in images.captures() if item['id'] == 'interactive-adaptive-good')
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            temporary_directory = tempfile.TemporaryDirectory
            def local_temp(**kwargs):
                return temporary_directory(prefix=kwargs['prefix'], dir=root)
            def setup(recipe, capture_root, cpf, env):
                self.assertEqual({key for key in env if key.startswith('CPF_')},
                                 {'CPF_HTTP_REPLAY'})
                work = capture_root / 'demo'
                work.mkdir()
                return work
            terminal = Mock(screen=screen(b'OK adaptive'), raw=b'OK adaptive', status=0)
            with patch.object(images.tempfile, 'TemporaryDirectory', side_effect=local_temp), \
                    patch.object(images, 'setup', side_effect=setup), \
                    patch.object(images, 'Terminal', return_value=terminal) as command:
                images.generate(item, Path(__file__).resolve(), root / 'capture.svg')
            self.assertEqual({key for key in command.call_args.args[2] if key.startswith('CPF_')},
                             {'CPF_HTTP_REPLAY'})
            self.assertEqual(command.call_args.args[0], 'cpf test --case adaptive')
            self.assertIn('OK adaptive', ''.join(images.screen_text((root / 'capture.svg').read_text())))

    def test_live_generation_freezes_presentation_before_terminal_rendering(self):
        item = next(item for item in images.captures() if item['id'] == 'ui-live')
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)
            temporary_directory = tempfile.TemporaryDirectory
            def local_temp(**kwargs):
                return temporary_directory(prefix=kwargs['prefix'], dir=root)
            def setup(recipe, capture_root, cpf, env):
                work = capture_root / 'demo'
                work.mkdir()
                return work
            terminal = Mock(screen=screen(b'Runs small running'), status=None)
            with patch.object(images.tempfile, 'TemporaryDirectory', side_effect=local_temp), \
                    patch.object(images, 'setup', side_effect=setup), \
                    patch.object(images, 'Terminal', return_value=terminal) as command:
                images.generate(item, Path(__file__).resolve(), root / 'capture.svg')
            self.assertEqual(command.call_args.args[2]['CPF_UI_CAPTURE'], '1')
            terminal.wait.assert_any_call('small', timeout=30, absent=['queued'],
                                          contains=['Runs', 'running'], quiet=0.0)
            self.assertIn('running', ''.join(images.screen_text((root / 'capture.svg').read_text())))

    def test_terminal_chapter_mentions_ascii_once_and_wrong_answer_has_room(self):
        chapter = (images.ROOT / 'book/src/terminal.md').read_text()
        self.assertEqual(chapter.count('--ascii'), 1)
        items = {item['id']: item for item in images.captures()}
        self.assertEqual(items['quick-wrong']['columns'], 110)

    def test_fetch_commands_show_the_normal_path_and_saved_html_is_separate(self):
        items = {item['id']: item for item in images.captures()}
        self.assertEqual(items['fetch']['command'], 'cpf fetch https://cses.fi/problemset/task/1068 --switch')
        self.assertEqual(items['fetch']['replay'], 'problem')
        self.assertEqual(items['fetch-contest']['command'], 'cpf fetch https://atcoder.jp/contests/abc086 --only A')
        self.assertEqual(items['fetch-contest']['replay'], 'contest')
        for item in items.values():
            self.assertNotIn('CPF_HTTP', item['command'])
            self.assertEqual(item.get('title', item['command']), item['command'])
            if '--from-html' in item['command']:
                self.assertEqual(item['id'], 'fetch-from-html')
                self.assertEqual(item['setup'], 'saved-html')

    def test_replays_use_fixture_wire_bytes_and_contest_selection(self):
        expected_urls = {
            'problem': ['https://cses.fi/problemset/task/1068'],
            'contest': ['https://atcoder.jp/contests/abc086/tasks',
                        'https://atcoder.jp/contests/abc086/tasks/abc086_a'],
            'product': ['https://atcoder.jp/contests/abc086/tasks/abc086_a'],
            'contests-picker': ['https://atcoder.jp/contests/'],
            'contests-tasks': ['https://atcoder.jp/contests/', 'https://atcoder.jp/contests/abc086/tasks'],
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
        _, contest = images.fixture_case('abc086')
        _, problem = images.fixture_case('product')
        self.assertIn(['A', problem['expect']['identity']], contest['expect']['members'])

    def test_local_setup_uses_cli_language_without_replacing_init_config(self):
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)

            def init_config(cpf, env, cwd, *args, **kwargs):
                if args == ('init',):
                    images.write(cwd, 'cpforge.toml', 'schema = 1\n')

            with patch.object(images, 'run', side_effect=init_config) as run:
                work = images.setup('local', root, Path('cpf'), {'XDG_CONFIG_HOME': str(root / 'config')})
            self.assertEqual((work / 'cpforge.toml').read_text(), 'schema = 1\n')
            self.assertIn(('add', 'sum', '--language', 'cpp'), [c.args[3:] for c in run.call_args_list])
            self.assertFalse((work / 'saved.html').exists())

    def test_light_capture_passes_an_isolated_user_config(self):
        item = next(item for item in images.captures() if item['id'] == 'ui-light')
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            work = Path(temp)
            images_setup = images.setup
            with patch.object(images, 'setup', return_value=work) as setup:
                # Run only the light wrapper; the regular UI recipe is reused.
                images_setup(item['setup'], work, Path('cpf'), {})
            setup.assert_called_once_with('ui', work, Path('cpf'), {})
            command = item['command'].split()
            self.assertEqual(command, ['cpf', '--config', 'light-user.toml', 'ui'])
            config = tomllib.loads((work / command[2]).read_text())
            self.assertEqual(config['ui']['theme']['preset'], 'light')
            self.assertFalse((work / 'cpforge.toml').exists())

    def test_active_link_capture_uses_two_local_cpp_problems_and_no_jobs(self):
        item = next(item for item in images.captures() if item['id'] == 'active-link')
        self.assertEqual(item['setup'], 'active-link')
        self.assertEqual(item['cwd'], '.')
        self.assertFalse(item['metrics'])
        self.assertEqual(item['command'].split(' && '), [
            'cpf switch sum', "cpf doctor | grep '^active'",
            'cpf switch other', "cpf doctor | grep '^active'"])
        self.assertLessEqual(len(item['command']), item['columns'])
        records = []
        for _ in range(2):
            with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
                root = Path(temp)
                initial = 'schema = 1\n# init settings\n'

                def init_config(cpf, env, cwd, *args, **kwargs):
                    if args == ('init',):
                        images.write(cwd, 'cpforge.toml', initial)

                with patch.object(images, 'run', side_effect=init_config) as run:
                    work = images.setup(item['setup'], root, Path('cpf'),
                                        {'XDG_CONFIG_HOME': str(root / 'config')})
                self.assertEqual([call.args[3:] for call in run.call_args_list], [
                    ('init',), ('add', 'sum', '--language', 'cpp'),
                    ('add', 'other', '--language', 'cpp')])
                config = (work / 'cpforge.toml').read_text()
                self.assertTrue(config.startswith(initial))
                self.assertEqual(tomllib.loads(config)['workspace'], {'active': 'active'})
                for name in ('sum', 'other'):
                    self.assertEqual((work / f'problems/local/{name}/main.cpp').read_text(),
                                     images.SUM_GOOD)
                records.append({str(path.relative_to(work)): path.read_bytes()
                                for path in work.rglob('*') if path.is_file()})
        self.assertEqual(records[0], records[1])

    def test_work_tabs_uses_replays_real_jobs_and_cli_tab_record(self):
        item = next(item for item in images.captures() if item['id'] == 'ui-work-tabs')
        self.assertEqual(images.REPLAY_CASES[item['replay']], ('abc086', 'product', 'cses'))
        with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
            root = Path(temp)

            fetch_replays = []

            def init_config(cpf, env, cwd, *args, **kwargs):
                if args == ('init',):
                    images.write(cwd, 'cpforge.toml', 'schema = 1\n')
                if args[0] == 'fetch':
                    fetch_replays.append(json.loads((root / 'replay.json').read_text()))

            with patch.object(images, 'run', side_effect=init_config) as run:
                work = images.setup(item['setup'], root, Path('cpf'),
                                    {'XDG_CONFIG_HOME': str(root / 'config')})
            self.assertEqual(fetch_replays, [images.replay_exchanges('contest'),
                                             images.replay_exchanges('problem')])
            self.assertEqual(json.loads((root / 'replay.json').read_text()), [])
            commands = [call.args[3:] for call in run.call_args_list]
            self.assertIn(('tabs', 'add', 'atcoder:abc086_a', 'cses:1068'), commands)
            self.assertIn(('tabs', 'add', '--contest', 'https://atcoder.jp/contests/abc086'), commands)
            self.assertIn(('--problem', 'cses:1068', 'test'), commands)
            self.assertIn(('--problem', 'atcoder:abc086_a', 'stress',
                           '--seed', '5', '--iterations', '1'), commands)
            self.assertFalse((work / '.cpforge/tabs.toml').exists())
            self.assertFalse((work / '.cpforge/runs').exists())
            generator = (work / 'problems/atcoder/abc086_a/gen.cpp').read_text()
            self.assertIn('std::stoull(argv[2]) != 5', generator)
            self.assertIn('std::chrono::seconds(30)', generator)
            stress = tomllib.loads((work / 'problems/atcoder/abc086_a/problem.toml').read_text())['stress']
            self.assertEqual(stress['generator']['deadline_s'], 60)
        self.assertEqual(item['steps'][-1]['keys'], '\x1b3')
        # Recorded results only: a live stress search would not render deterministically.
        self.assertIn('1068 ✓', item['steps'][-1]['contains'])
        self.assertIn('1/1 ✓', item['steps'][-1]['contains'])
        self.assertFalse(any('stress' in step.get('wait', '') for step in item['steps']))

    def test_quick_start_preserves_workspace_and_fetched_metadata(self):
        chapter = (images.ROOT / 'book/src/quick-start.md').read_text()
        self.assertEqual(re.findall(r'```cpp\n(.*?)```', chapter, re.DOTALL),
                         [images.CPP_BAD, images.CPP_GOOD])
        for recipe, source in [('quick-bad', images.CPP_BAD), ('quick-good', images.CPP_GOOD)]:
            with self.subTest(recipe=recipe), tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
                root = Path(temp)
                metadata = 'schema = 1\n[problem]\nid = "cses:1068"\ntitle = "Weird Algorithm"\n'

                def create_records(cpf, env, cwd, *args, **kwargs):
                    if args == ('init',):
                        images.write(cwd, 'cpforge.toml', 'schema = 1\n')
                    elif args == ('fetch', 'https://cses.fi/problemset/task/1068', '--switch'):
                        images.write(cwd, 'problems/cses/1068/problem.toml', metadata)

                env = {'XDG_CONFIG_HOME': str(root / 'config')}
                with patch.object(images, 'run', side_effect=create_records) as run:
                    work = images.setup(recipe, root, Path('cpf'), env)
                self.assertEqual((work / 'cpforge.toml').read_text(), 'schema = 1\n')
                # The guide's one-time user setting, not a per-problem edit.
                self.assertEqual((root / 'config/cpforge/config.toml').read_text(),
                                 'schema = 1\ndefault_language = "cpp"\n')
                self.assertEqual((work / 'problems/cses/1068/problem.toml').read_text(), metadata)
                problem = work / 'problems/cses/1068'
                self.assertTrue((problem / 'problem.toml').read_text().startswith(metadata))
                self.assertEqual((problem / 'main.cpp').read_text(), source)
                self.assertFalse((problem / 'main.py').exists())
                self.assertFalse((work / 'saved.html').exists())
                self.assertEqual([c.args[3:] for c in run.call_args_list], [
                    ('init',), ('fetch', 'https://cses.fi/problemset/task/1068', '--switch')])

    def test_selection_recipe_and_picker_filter_are_deterministic(self):
        items = {item['id']: item for item in images.captures()}
        picker = items['switch-picker']
        self.assertEqual(picker['command'], 'cpf switch')
        self.assertEqual(picker['steps'][1]['keys'], 'weird')
        self.assertEqual(picker['steps'][1]['absent'], ['timus:1068', 'atcoder:abc086_a'])
        records = []
        for _ in range(2):
            with tempfile.TemporaryDirectory(dir=images.ROOT) as temp:
                root = Path(temp)
                with patch.object(images, 'run') as run:
                    work = images.setup('selection', root, Path('cpf'), {})
                self.assertEqual([c.args[3:] for c in run.call_args_list], [('init',)])
                records.append({str(path.relative_to(work)): path.read_bytes()
                                for path in work.rglob('problem.toml')})
        self.assertEqual(records[0], records[1])
        self.assertEqual(len(records[0]), 3)

    def test_generated_site_table_is_current_and_covers_adapters(self):
        rows = [line for line in sites.table().splitlines() if line.startswith('|')]
        self.assertTrue(rows)
        # Markdown renders a table only when the separator matches the header.
        self.assertEqual({line.count('|') for line in rows}, {rows[0].count('|')})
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
